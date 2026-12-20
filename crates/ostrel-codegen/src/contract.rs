//! A contract's ops as a stub needs them, read from a `CodeGeneratorRequest`.
//!
//! One invocation writes the stubs of **one** contract: the files to generate all belong to one protobuf
//! package, whose transitive closure becomes the canonical descriptor set the stub embeds. Everything a
//! stub cannot express — a type of another package, a key on a stream — is
//! refused here, so the emitter only ever writes code that compiles.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use ostrel_gateway_proto::canonical_descriptor_set::{
    CanonicalDescriptorSet, CanonicalizeError, canonicalize,
};
use ostrel_gateway_proto::identifiers::{ContractPackage, ContractPackageError, OpId, OpIdError};
use ostrel_gateway_proto::op_options::{is_deprecated, read_op_options, read_service_defaults};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{
    Delivery, Dispatch, Idempotency, OpOptions, group_selection, idempotency,
};
use prost_reflect::prost::DecodeError;
use prost_reflect::{
    DescriptorPool, FieldDescriptor, FileDescriptor, Kind, MessageDescriptor, MethodDescriptor,
    ServiceDescriptor,
};

use crate::request::Request;

/// One contract: its package, the services a stub is written for, and the canonical descriptor set a
/// responder registers the contract by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    package: ContractPackage,
    services: Vec<Service>,
    sources: Vec<SourceFile>,
    descriptor_set: CanonicalDescriptorSet,
}

/// A `.proto` file of the contract's package, with what the generators of the message types read from it
/// to place those types: where a stub finds the messages its ops name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    name: String,
    java_package: Option<String>,
    java_outer_classname: Option<String>,
    java_multiple_files: bool,
    top_level_names: Vec<String>,
    /// Every name `protoc` compares the outer class name against: the simple name of every message and enum
    /// of the file at any depth, and of every service.
    names_the_outer_class_cannot_take: Vec<String>,
    nested_module_owners: Vec<String>,
    type_count: usize,
}

/// One protobuf `service` of a contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    name: String,
    ops: Vec<Op>,
}

/// One op of a service, with everything about it a stub has to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Op {
    id: OpId,
    method: String,
    request: MessageType,
    response: MessageType,
    declared_errors: Vec<MessageType>,
    deprecated: bool,
    key_field: Option<KeyField>,
    key_header: Option<HeaderKey>,
    caller_targets_group: bool,
    broadcast: bool,
    delivery: Delivery,
    pattern: ExchangePattern,
}

/// The five shapes a stub gives an op: how its caller starts it and how its responder serves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Shape {
    /// One request, one response.
    Unary,
    /// One request dispatched to every group, a response from each.
    Broadcast,
    RequestStream,
    StreamRequest,
    Channel,
}

/// Whether an op that reads its key from the call's header requires one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderKey {
    Required,
    Optional,
}

/// A message type of a contract, named both as protobuf knows it and as the messages it is nested in
/// lead to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageType {
    full_name: String,
    nesting: Vec<String>,
    source: SourceFile,
}

/// The idempotency key field of an op: the singular message fields that lead to the key, and the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyField {
    path: String,
    messages: Vec<String>,
    places: Vec<FieldPlace>,
    leaf: KeyFieldLeaf,
}

/// Where a field sits in its message, which the emitters read the accessors of the language's own generator by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldPlace {
    number: i32,
    oneof: Option<String>,
    repeated_siblings: Vec<String>,
}

impl FieldPlace {
    pub fn number(&self) -> i32 {
        self.number
    }

    /// The proto name of the `oneof` the field is a member of, none for a field that is in no `oneof` and for
    /// a proto3 `optional`, which protobuf models as a `oneof` of its own that no language shows.
    pub fn oneof(&self) -> Option<&str> {
        self.oneof.as_deref()
    }

    /// The proto names of the message's repeated fields and maps, whose accessors (`<name>List`,
    /// `<name>Count`) a singular field of another name can clash with.
    pub fn repeated_siblings(&self) -> &[String] {
        &self.repeated_siblings
    }

    #[cfg(test)]
    pub(crate) fn beside(number: i32, repeated_siblings: &[&str]) -> Self {
        Self {
            number,
            oneof: None,
            repeated_siblings: repeated_siblings
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
        }
    }

    fn of(field: &FieldDescriptor) -> Self {
        Self {
            number: i32::try_from(field.number()).unwrap_or_default(),
            oneof: field
                .containing_oneof()
                .filter(|oneof| !oneof.is_synthetic())
                .map(|oneof| oneof.name().to_owned()),
            repeated_siblings: field
                .parent_message()
                .fields()
                .filter(|sibling| sibling.is_list() || sibling.is_map())
                .map(|sibling| sibling.name().to_owned())
                .collect(),
        }
    }
}

/// The field holding an idempotency key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyFieldLeaf {
    name: String,
    kind: ScalarKind,
    explicit_presence: bool,
    place: FieldPlace,
}

/// The kinds of field an idempotency key may be held in, each empty in its own way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScalarKind {
    Text,
    Bytes,
    Integer,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ContractError {
    #[error("the request names no file to generate")]
    NothingToGenerate,
    /// The reason is kept as text: a failure's only use is the message the plugin writes into its
    /// response, and `prost-reflect`'s own error is neither comparable nor clonable.
    #[error("the request's files do not link: {reason}")]
    FilesDoNotLink { reason: String },
    #[error("the request names `{file}` to generate but does not carry its descriptor")]
    FileNotInRequest { file: String },
    #[error("`{file}` declares no package, so it belongs to no contract")]
    FileWithoutPackage { file: String },
    #[error("the package `{package}` of `{file}` is no contract: {source}")]
    Package {
        file: String,
        package: String,
        #[source]
        source: ContractPackageError,
    },
    #[error(
        "the files to generate belong to the contracts {}; generate one contract per invocation",
        quoted(packages)
    )]
    MoreThanOneContract { packages: Vec<String> },
    #[error("the contract `{package}` declares no service with an rpc")]
    NoOps { package: ContractPackage },
    #[error("`{service}.{method}` of the contract `{package}` is no op: {source}")]
    NotAnOp {
        package: ContractPackage,
        service: String,
        method: String,
        #[source]
        source: OpIdError,
    },
    #[error("the `(ostrel.op)` options of `{op}` do not read: {source}")]
    OpOptions {
        op: OpId,
        #[source]
        source: DecodeError,
    },
    #[error("the `(ostrel.service_defaults)` options of `{service}` do not read: {source}")]
    ServiceDefaults {
        service: String,
        #[source]
        source: DecodeError,
    },
    #[error(
        "`{op}` is a streaming op, which has no {option}: a stream is never retried or deduplicated"
    )]
    StreamingOpOption { op: OpId, option: &'static str },
    #[error(
        "`{op}` names the type `{type_name}` of another package, which the generated stub cannot reach"
    )]
    TypeOutsideContract { op: OpId, type_name: String },
    #[error("`{op}` declares the error `{type_name}`, which is no message type of the contract")]
    DeclaredErrorUnknown { op: OpId, type_name: String },
    #[error("`{op}` declares the error `{type_name}` more than once")]
    DuplicateDeclaredError { op: OpId, type_name: String },
    #[error("the idempotency key field of `{op}` is no field path: {source}")]
    KeyField {
        op: OpId,
        #[source]
        source: KeyFieldError,
    },
    #[error("the descriptor set of the contract has no canonical form: {0}")]
    NotCanonical(#[source] CanonicalizeError),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyFieldError {
    #[error("it is empty")]
    Empty,
    #[error("`{path}` has an empty segment")]
    EmptySegment { path: String },
    #[error("`{message}` has no field `{field}`")]
    FieldUnknown { message: String, field: String },
    #[error("`{field}` is repeated or a map, and an idempotency key is a single value")]
    NotSingular { field: String },
    #[error("`{field}` is no message, so the path cannot continue through it")]
    NotAMessage { field: String },
    #[error("`{field}` is no string, bytes or integer field")]
    NotAKey { field: String },
}

fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Contract {
    /// The contract of the files `request` names to generate.
    pub fn of_request(request: &Request) -> Result<Self, ContractError> {
        if request.file_to_generate().is_empty() {
            return Err(ContractError::NothingToGenerate);
        }
        let pool = DescriptorPool::decode(request.descriptor_set()).map_err(|error| {
            ContractError::FilesDoNotLink {
                reason: error.to_string(),
            }
        })?;
        if let Some((first, second)) = fields_of_one_camel_name(&pool) {
            return Err(ContractError::FilesDoNotLink {
                reason: format!(
                    "camel-case name of field '{first}' conflicts with field '{second}'"
                ),
            });
        }
        let generated = generated_files(request, &pool)?;
        let package = package_of(&generated)?;
        let services = services_of(&generated, &package)?;
        if services.iter().all(|service| service.ops.is_empty()) {
            return Err(ContractError::NoOps { package });
        }
        Ok(Self {
            sources: sources_of(&pool, &package),
            package,
            services: services
                .into_iter()
                .filter(|service| !service.ops.is_empty())
                .collect(),
            descriptor_set: canonicalize(request.descriptor_set())
                .map_err(ContractError::NotCanonical)?,
        })
    }

    pub fn package(&self) -> &ContractPackage {
        &self.package
    }

    pub fn services(&self) -> &[Service] {
        &self.services
    }

    pub fn descriptor_set(&self) -> &CanonicalDescriptorSet {
        &self.descriptor_set
    }

    /// Every file of the contract's package the request carries, whether or not it is generated: a message
    /// an op names may be declared in any of them.
    pub fn sources(&self) -> &[SourceFile] {
        &self.sources
    }
}

impl SourceFile {
    /// The path of the file as the request names it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The `java_package` option, which is none where the file sets none or sets it empty.
    pub(crate) fn java_package(&self) -> Option<&str> {
        self.java_package.as_deref()
    }

    pub(crate) fn java_outer_classname(&self) -> Option<&str> {
        self.java_outer_classname.as_deref()
    }

    pub(crate) fn java_multiple_files(&self) -> bool {
        self.java_multiple_files
    }

    /// Every name the outer class of the file cannot take: `protoc` appends `OuterClass` to its own name
    /// where a message or an enum of the file has it, nested ones included, or a service does.
    pub(crate) fn names_the_outer_class_cannot_take(&self) -> &[String] {
        &self.names_the_outer_class_cannot_take
    }

    #[cfg(test)]
    fn bare(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            java_package: None,
            java_outer_classname: None,
            java_multiple_files: false,
            top_level_names: Vec::new(),
            names_the_outer_class_cannot_take: Vec::new(),
            nested_module_owners: Vec::new(),
            type_count: 0,
        }
    }

    /// The names of the top-level messages for which `prost` writes a module beside the message: those with
    /// a nested message or enum that is no map entry, or a `oneof` that is no proto3 `optional`.
    pub(crate) fn messages_with_a_nested_module(&self) -> &[String] {
        &self.nested_module_owners
    }

    /// The names of the file's messages then its enums: the types protoc writes a class for.
    pub(crate) fn top_level_types(&self) -> &[String] {
        self.top_level_names
            .get(..self.type_count)
            .unwrap_or_default()
    }
}

impl Service {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn ops(&self) -> &[Op] {
        &self.ops
    }
}

impl Op {
    pub fn id(&self) -> &OpId {
        &self.id
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    pub fn request_type(&self) -> &MessageType {
        &self.request
    }

    pub fn response_type(&self) -> &MessageType {
        &self.response
    }

    pub fn declared_errors(&self) -> &[MessageType] {
        &self.declared_errors
    }

    /// Whether the rpc or its service carries the standard `deprecated` option.
    pub fn is_deprecated(&self) -> bool {
        self.deprecated
    }

    /// The field a caller's idempotency key is read from, which a stub checks before it sends.
    pub fn key_field(&self) -> Option<&KeyField> {
        self.key_field.as_ref()
    }

    /// Whether the op reads its idempotency key from the call's header, which a caller may set.
    pub fn takes_key_from_header(&self) -> bool {
        self.key_header.is_some()
    }

    /// Whether the op requires a key and reads it from the call's header, so a call that names none is given
    /// one.
    pub fn requires_a_generated_key_in_header(&self) -> bool {
        self.key_header == Some(HeaderKey::Required)
    }

    /// Whether a second execution of the op is its contract: `AT_LEAST_ONCE`. An at-most-once op's record of a
    /// key is deleted when its call ends `RESPONDER_LOST`, `RESPONDER_FAILED`, `UNAVAILABLE` and the like, so
    /// that a later request with the key executes: a caller may repeat such a call, the sdk never does.
    pub fn delivers_at_least_once(&self) -> bool {
        self.delivery == Delivery::AtLeastOnce
    }

    /// The exchange pattern of the op: how many requests and responses its call carries.
    pub fn exchange_pattern(&self) -> ExchangePattern {
        self.pattern
    }

    /// The shape the stub of the op takes.
    pub fn shape(&self) -> Shape {
        match self.exchange_pattern() {
            ExchangePattern::RequestResponse | ExchangePattern::Unspecified if self.broadcast => {
                Shape::Broadcast
            }
            ExchangePattern::RequestResponse | ExchangePattern::Unspecified => Shape::Unary,
            ExchangePattern::RequestStream => Shape::RequestStream,
            ExchangePattern::StreamRequest => Shape::StreamRequest,
            ExchangePattern::Channel => Shape::Channel,
        }
    }

    /// Whether the op is one of the three streaming patterns.
    pub fn is_streaming(&self) -> bool {
        !matches!(self.exchange_pattern(), ExchangePattern::RequestResponse)
    }

    /// Whether the op dispatches to every group, so its caller reads a result for each.
    pub fn is_broadcast(&self) -> bool {
        self.broadcast
    }

    /// Whether the caller names the group: `TARGETED` without a target in the op's own policy.
    pub fn caller_targets_group(&self) -> bool {
        self.caller_targets_group
    }
}

impl MessageType {
    pub fn full_name(&self) -> &str {
        &self.full_name
    }

    /// The type's own name, preceded by every message it is nested in, outermost first.
    pub fn nesting(&self) -> &[String] {
        &self.nesting
    }

    /// The name of the `.proto` file that declares the type.
    pub fn file(&self) -> &str {
        self.source.name()
    }

    /// The file that declares the type, with the options its message generators read.
    pub fn source(&self) -> &SourceFile {
        &self.source
    }

    /// The type as the stub of `package` names it, or nothing when it belongs to another package.
    fn of(message: &MessageDescriptor, package: &ContractPackage) -> Option<Self> {
        Self::in_file(
            message.full_name(),
            package.as_str(),
            source_file_of(&message.parent_file()),
        )
    }

    /// A type of `package` declared in a file that sets no option, for the tests of what names a type.
    #[cfg(test)]
    pub(crate) fn named(full_name: &str, package: &str, file: &str) -> Self {
        Self::in_file(full_name, package, SourceFile::bare(file))
            .unwrap_or_else(|| panic!("`{full_name}` is no type of the package `{package}`"))
    }

    fn in_file(full_name: &str, package: &str, source: SourceFile) -> Option<Self> {
        let relative = full_name.strip_prefix(package)?.strip_prefix('.')?;
        Some(Self {
            full_name: full_name.to_owned(),
            nesting: relative.split('.').map(str::to_owned).collect(),
            source,
        })
    }
}

impl KeyField {
    /// The path as the op's options wrote it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The proto names of the singular message fields that lead to the key, outermost first.
    pub fn messages(&self) -> &[String] {
        &self.messages
    }

    /// Where each of `messages` sits in its message, in the same order.
    pub fn places(&self) -> &[FieldPlace] {
        &self.places
    }

    pub fn leaf(&self) -> &KeyFieldLeaf {
        &self.leaf
    }

    /// Whether a request can leave the key empty: any request can where a message on the path may be
    /// absent or the field is text, bytes or optional, and none can where the field is an integer that is
    /// always there, since every integer, 0 included, is a key.
    pub fn can_be_empty(&self) -> bool {
        !self.messages.is_empty() || self.leaf.can_be_empty()
    }
}

impl KeyFieldLeaf {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> ScalarKind {
        self.kind
    }

    pub fn place(&self) -> &FieldPlace {
        &self.place
    }

    /// The proto name of the `oneof` the field is a member of, if any.
    pub fn oneof(&self) -> Option<&str> {
        self.place.oneof()
    }

    /// Whether the field tells an absent key from an empty one, as an `optional` field does.
    pub fn has_explicit_presence(&self) -> bool {
        self.explicit_presence
    }

    pub(crate) fn can_be_empty(&self) -> bool {
        !matches!(
            (self.kind, self.explicit_presence),
            (ScalarKind::Integer, false)
        )
    }
}

/// The files of the pool that declare `package`, by name, so that no answer depends on the order the
/// request lists its descriptors in.
fn sources_of(pool: &DescriptorPool, package: &ContractPackage) -> Vec<SourceFile> {
    let mut sources: Vec<SourceFile> = pool
        .files()
        .filter(|file| file.package_name() == package.as_str())
        .map(|file| source_file_of(&file))
        .collect();
    sources.sort_by(|left, right| left.name.cmp(&right.name));
    sources
}

/// The first two fields of one message of `pool` whose camel-case names are the same, in the order they are
/// declared. `protoc` writes the accessors of both from that one name and tells them apart by appending the
/// field number (`getV2Key1`, `getV2Key2`), which a stub cannot name. The descriptor pool refuses such a pair
/// for proto3 alone, so it is sought here for every syntax, by the pool's own rule, which is protobuf's: the
/// underscores are dropped and the rest compared without case (`v2key` with `v2_key`, `foo` with `Foo`,
/// `order_id` with `orderID`, `ab_c` with `a_bc`). It refuses a little more than `protoc`'s own accessors
/// collide over, and a contract refused is better than a stub that does not compile.
fn fields_of_one_camel_name(pool: &DescriptorPool) -> Option<(String, String)> {
    pool.files()
        .flat_map(|file| file.file_descriptor_proto().message_type.clone())
        .find_map(|message| fields_of_one_camel_name_in(&message))
}

fn fields_of_one_camel_name_in(message: &prost_types::DescriptorProto) -> Option<(String, String)> {
    let mut by_camel: BTreeMap<String, String> = BTreeMap::new();
    for name in message.field.iter().filter_map(|field| field.name.clone()) {
        match by_camel.entry(camel_case_name(&name)) {
            Entry::Occupied(first) => return Some((first.get().clone(), name)),
            Entry::Vacant(free) => {
                free.insert(name);
            }
        }
    }
    message
        .nested_type
        .iter()
        .find_map(fields_of_one_camel_name_in)
}

/// The name two fields of one message must not share: the name without its underscores, in lower case.
fn camel_case_name(name: &str) -> String {
    name.chars()
        .filter(|character| *character != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn source_file_of(file: &FileDescriptor) -> SourceFile {
    let proto = file.file_descriptor_proto();
    let options = proto.options.clone().unwrap_or_default();
    let types: Vec<String> = proto
        .message_type
        .iter()
        .filter_map(|message| message.name.clone())
        .chain(proto.enum_type.iter().filter_map(|item| item.name.clone()))
        .collect();
    let type_count = types.len();
    let nested_module_owners = proto
        .message_type
        .iter()
        .filter(|message| has_a_nested_module(message))
        .filter_map(|message| message.name.clone())
        .collect();
    let mut every_type_name: Vec<String> = Vec::new();
    for message in &proto.message_type {
        type_names_of(message, &mut every_type_name);
    }
    every_type_name.extend(proto.enum_type.iter().filter_map(|item| item.name.clone()));
    every_type_name.extend(
        proto
            .service
            .iter()
            .filter_map(|service| service.name.clone()),
    );
    SourceFile {
        name: file.name().to_owned(),
        java_package: options.java_package.filter(|package| !package.is_empty()),
        java_outer_classname: options.java_outer_classname.filter(|name| !name.is_empty()),
        java_multiple_files: options.java_multiple_files.unwrap_or(false),
        names_the_outer_class_cannot_take: every_type_name,
        top_level_names: types
            .into_iter()
            .chain(
                proto
                    .service
                    .iter()
                    .filter_map(|service| service.name.clone()),
            )
            .collect(),
        nested_module_owners,
        type_count,
    }
}

/// The simple name of `message` and of every message and enum nested in it, at any depth: `protoc` compares
/// the name of the outer class it writes against each of them.
fn type_names_of(message: &prost_types::DescriptorProto, names: &mut Vec<String>) {
    names.extend(message.name.clone());
    names.extend(
        message
            .enum_type
            .iter()
            .filter_map(|item| item.name.clone()),
    );
    for nested in &message.nested_type {
        type_names_of(nested, names);
    }
}

fn has_a_nested_module(message: &prost_types::DescriptorProto) -> bool {
    let real_oneofs = message.oneof_decl.len()
        - message
            .field
            .iter()
            .filter(|field| field.proto3_optional())
            .count();
    message.nested_type.iter().any(|nested| {
        !nested
            .options
            .as_ref()
            .is_some_and(prost_types::MessageOptions::map_entry)
    }) || !message.enum_type.is_empty()
        || real_oneofs > 0
}

/// The descriptors of the files the request names to generate, in the order it names them.
fn generated_files(
    request: &Request,
    pool: &DescriptorPool,
) -> Result<Vec<FileDescriptor>, ContractError> {
    request
        .file_to_generate()
        .iter()
        .map(|file| {
            pool.get_file_by_name(file)
                .ok_or_else(|| ContractError::FileNotInRequest { file: file.clone() })
        })
        .collect()
}

/// The one contract the generated files belong to.
fn package_of(generated: &[FileDescriptor]) -> Result<ContractPackage, ContractError> {
    let mut packages: Vec<(String, String)> = Vec::new();
    for file in generated {
        let package = file.package_name();
        if package.is_empty() {
            return Err(ContractError::FileWithoutPackage {
                file: file.name().to_owned(),
            });
        }
        if !packages.iter().any(|(known, _)| known == package) {
            packages.push((package.to_owned(), file.name().to_owned()));
        }
    }
    if let [(package, file)] = packages.as_slice() {
        return package.parse().map_err(|source| ContractError::Package {
            file: file.clone(),
            package: package.clone(),
            source,
        });
    }
    packages.sort();
    Err(ContractError::MoreThanOneContract {
        packages: packages.into_iter().map(|(package, _)| package).collect(),
    })
}

fn services_of(
    generated: &[FileDescriptor],
    package: &ContractPackage,
) -> Result<Vec<Service>, ContractError> {
    generated
        .iter()
        .flat_map(FileDescriptor::services)
        .map(|service| service_of(&service, package))
        .collect()
}

fn service_of(
    service: &ServiceDescriptor,
    package: &ContractPackage,
) -> Result<Service, ContractError> {
    let defaults =
        read_service_defaults(service).map_err(|source| ContractError::ServiceDefaults {
            service: service.full_name().to_owned(),
            source,
        })?;
    Ok(Service {
        name: service.name().to_owned(),
        ops: service
            .methods()
            .map(|method| op_of(&method, &defaults, package))
            .collect::<Result<_, _>>()?,
    })
}

fn op_of(
    method: &MethodDescriptor,
    defaults: &OpOptions,
    package: &ContractPackage,
) -> Result<Op, ContractError> {
    let service = method.parent_service().name().to_owned();
    let id: OpId = format!("{package}.{service}/{}", method.name())
        .parse()
        .map_err(|source| ContractError::NotAnOp {
            package: package.clone(),
            service,
            method: method.name().to_owned(),
            source,
        })?;
    let options = merged_options(
        read_op_options(method).map_err(|source| ContractError::OpOptions {
            op: id.clone(),
            source,
        })?,
        defaults,
    );
    let pattern = exchange_pattern(method);
    if pattern != ExchangePattern::RequestResponse {
        if options.idempotency.is_some() {
            return Err(ContractError::StreamingOpOption {
                op: id,
                option: "idempotency key",
            });
        }
        if options.dispatch() == Dispatch::Broadcast {
            return Err(ContractError::StreamingOpOption {
                op: id,
                option: "broadcast dispatch",
            });
        }
    }
    Ok(Op {
        request: message_type(&method.input(), &id, package)?,
        response: message_type(&method.output(), &id, package)?,
        declared_errors: declared_errors(&options, method, &id, package)?,
        deprecated: is_deprecated(method),
        key_field: key_field(&options, method, &id)?,
        key_header: takes_key_from_header(&options).then(|| {
            if options.delivery() == Delivery::AtLeastOnce {
                HeaderKey::Required
            } else {
                HeaderKey::Optional
            }
        }),
        caller_targets_group: caller_targets_group(&options),
        broadcast: options.dispatch() == Dispatch::Broadcast,
        delivery: options.delivery(),
        pattern,
        method: method.name().to_owned(),
        id,
    })
}

fn exchange_pattern(method: &MethodDescriptor) -> ExchangePattern {
    match (method.is_client_streaming(), method.is_server_streaming()) {
        (false, false) => ExchangePattern::RequestResponse,
        (false, true) => ExchangePattern::RequestStream,
        (true, false) => ExchangePattern::StreamRequest,
        (true, true) => ExchangePattern::Channel,
    }
}

fn message_type(
    message: &MessageDescriptor,
    op: &OpId,
    package: &ContractPackage,
) -> Result<MessageType, ContractError> {
    MessageType::of(message, package).ok_or_else(|| ContractError::TypeOutsideContract {
        op: op.clone(),
        type_name: message.full_name().to_owned(),
    })
}

fn declared_errors(
    options: &OpOptions,
    method: &MethodDescriptor,
    op: &OpId,
    package: &ContractPackage,
) -> Result<Vec<MessageType>, ContractError> {
    let mut declared: Vec<MessageType> = Vec::new();
    for type_name in &options.errors {
        let message = method
            .parent_pool()
            .get_message_by_name(type_name)
            .ok_or_else(|| ContractError::DeclaredErrorUnknown {
                op: op.clone(),
                type_name: type_name.clone(),
            })?;
        let error = message_type(&message, op, package)?;
        if declared
            .iter()
            .any(|known| known.full_name() == error.full_name())
        {
            return Err(ContractError::DuplicateDeclaredError {
                op: op.clone(),
                type_name: type_name.clone(),
            });
        }
        declared.push(error);
    }
    Ok(declared)
}

fn caller_targets_group(options: &OpOptions) -> bool {
    options.group_selection.as_ref().is_some_and(|selection| {
        selection.mode() == group_selection::Mode::Targeted && selection.target.is_none()
    })
}

fn takes_key_from_header(options: &OpOptions) -> bool {
    matches!(
        options
            .idempotency
            .as_ref()
            .and_then(|idempotency| idempotency.source.as_ref()),
        Some(idempotency::Source::KeyHeader(true))
    )
}

fn key_field(
    options: &OpOptions,
    method: &MethodDescriptor,
    op: &OpId,
) -> Result<Option<KeyField>, ContractError> {
    let Some(idempotency::Source::KeyField(path)) = options
        .idempotency
        .as_ref()
        .and_then(|idempotency| idempotency.source.as_ref())
    else {
        return Ok(None);
    };
    resolve_key_field(path, &method.input())
        .map(Some)
        .map_err(|source| ContractError::KeyField {
            op: op.clone(),
            source,
        })
}

/// The path `key_field` names, walked from the op's request through singular message fields to the
/// singular string, bytes or integer field that holds the key.
fn resolve_key_field(path: &str, request: &MessageDescriptor) -> Result<KeyField, KeyFieldError> {
    if path.is_empty() {
        return Err(KeyFieldError::Empty);
    }
    if path.split('.').any(str::is_empty) {
        return Err(KeyFieldError::EmptySegment {
            path: path.to_owned(),
        });
    }
    let (through, leaf_name) = path.rsplit_once('.').unwrap_or(("", path));
    let mut messages = Vec::new();
    let mut places = Vec::new();
    let mut holder = request.clone();
    for segment in through.split('.').filter(|segment| !segment.is_empty()) {
        let field = singular_field(&holder, segment)?;
        let Kind::Message(nested) = field.kind() else {
            return Err(KeyFieldError::NotAMessage {
                field: segment.to_owned(),
            });
        };
        messages.push(segment.to_owned());
        places.push(FieldPlace::of(&field));
        holder = nested;
    }
    Ok(KeyField {
        path: path.to_owned(),
        messages,
        places,
        leaf: leaf_of(&singular_field(&holder, leaf_name)?)?,
    })
}

/// The field `name` of `holder`, which an idempotency key path may only walk through or end at when it
/// holds a single value.
fn singular_field(
    holder: &MessageDescriptor,
    name: &str,
) -> Result<FieldDescriptor, KeyFieldError> {
    let field = holder
        .get_field_by_name(name)
        .ok_or_else(|| KeyFieldError::FieldUnknown {
            message: holder.full_name().to_owned(),
            field: name.to_owned(),
        })?;
    if field.is_list() || field.is_map() {
        return Err(KeyFieldError::NotSingular {
            field: name.to_owned(),
        });
    }
    Ok(field)
}

fn leaf_of(field: &FieldDescriptor) -> Result<KeyFieldLeaf, KeyFieldError> {
    let kind = match field.kind() {
        Kind::String => ScalarKind::Text,
        Kind::Bytes => ScalarKind::Bytes,
        Kind::Int32
        | Kind::Int64
        | Kind::Uint32
        | Kind::Uint64
        | Kind::Sint32
        | Kind::Sint64
        | Kind::Fixed32
        | Kind::Fixed64
        | Kind::Sfixed32
        | Kind::Sfixed64 => ScalarKind::Integer,
        Kind::Double | Kind::Float | Kind::Bool | Kind::Message(_) | Kind::Enum(_) => {
            return Err(KeyFieldError::NotAKey {
                field: field.name().to_owned(),
            });
        }
    };
    Ok(KeyFieldLeaf {
        name: field.name().to_owned(),
        kind,
        explicit_presence: field.supports_presence(),
        place: FieldPlace::of(field),
    })
}

/// The op's own options over its service's defaults, field by field for every field a stub reads. A
/// layer sets or overrides a field and never unsets one, and an empty repeated field is not set.
fn merged_options(op: OpOptions, defaults: &OpOptions) -> OpOptions {
    let mut merged = op;
    if merged.dispatch() == Dispatch::Unspecified {
        merged.set_dispatch(defaults.dispatch());
    }
    if merged.errors.is_empty() {
        merged.errors.clone_from(&defaults.errors);
    }
    merged.idempotency = merged_idempotency(merged.idempotency, defaults.idempotency.as_ref());
    merged.group_selection = match (merged.group_selection, defaults.group_selection.clone()) {
        (Some(mut selection), Some(default)) => {
            if selection.mode() == group_selection::Mode::Unspecified {
                selection.set_mode(default.mode());
            }
            if selection.target.is_none() {
                selection.target = default.target;
            }
            Some(selection)
        }
        (selection, default) => selection.or(default),
    };
    merged
}

/// The key a stub reads comes from one layer: a `source` set lower down replaces the one above, as a
/// protobuf `oneof` does.
fn merged_idempotency(
    op: Option<Idempotency>,
    defaults: Option<&Idempotency>,
) -> Option<Idempotency> {
    match (op, defaults) {
        (Some(idempotency), Some(default)) if idempotency.source.is_none() => Some(Idempotency {
            source: default.source.clone(),
            ..idempotency
        }),
        (Some(idempotency), _) => Some(idempotency),
        (None, default) => default.cloned(),
    }
}

#[cfg(test)]
#[path = "contract_test.rs"]
mod contract_test;
