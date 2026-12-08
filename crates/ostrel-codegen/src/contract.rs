//! A contract's ops as a stub needs them, read from a `CodeGeneratorRequest`.
//!
//! One invocation writes the stubs of **one** contract: the files to generate all belong to one protobuf
//! package, whose transitive closure becomes the canonical descriptor set the stub embeds. Everything a
//! stub cannot express — a streaming exchange pattern, a type of another package — is
//! refused here, so the emitter only ever writes code that compiles.

use std::sync::LazyLock;

use ostrel_proto::canonical_descriptor_set::{
    CanonicalDescriptorSet, CanonicalizeError, canonicalize,
};
use ostrel_proto::identifiers::{ContractPackage, ContractPackageError, OpId, OpIdError};
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::{
    Delivery, Dispatch, FILE_DESCRIPTOR_SET, Idempotency, OpOptions, group_selection, idempotency,
};
use prost::Message as _;
use prost_reflect::prost::DecodeError;
use prost_reflect::{
    DescriptorPool, DynamicMessage, ExtensionDescriptor, FieldDescriptor, FileDescriptor, Kind,
    MessageDescriptor, MethodDescriptor, ServiceDescriptor,
};

use crate::request::Request;

/// One contract: its package, the services a stub is written for, and the canonical descriptor set a
/// responder registers the contract by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    package: ContractPackage,
    services: Vec<Service>,
    descriptor_set: CanonicalDescriptorSet,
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
    at_least_once: bool,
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
}

/// The idempotency key field of an op: the singular message fields that lead to the key, and the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyField {
    path: String,
    messages: Vec<String>,
    leaf: KeyFieldLeaf,
}

/// The field holding an idempotency key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyFieldLeaf {
    name: String,
    kind: ScalarKind,
    explicit_presence: bool,
}

/// The kinds of field an idempotency key may be held in, each empty in its own way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarKind {
    Text,
    Bytes,
    Integer,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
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
        "this release generates no stub for `{op}`, whose exchange pattern is {}",
        pattern.as_str_name()
    )]
    UnsupportedExchangePattern { op: OpId, pattern: ExchangePattern },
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
        let generated = generated_files(request, &pool)?;
        let package = package_of(&generated)?;
        let services = services_of(&generated, &package)?;
        if services.iter().all(|service| service.ops.is_empty()) {
            return Err(ContractError::NoOps { package });
        }
        Ok(Self {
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
        self.at_least_once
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

    /// The type as the stub of `package` names it, or nothing when it belongs to another package.
    fn of(message: &MessageDescriptor, package: &ContractPackage) -> Option<Self> {
        let relative = message
            .full_name()
            .strip_prefix(package.as_str())?
            .strip_prefix('.')?;
        Some(Self {
            full_name: message.full_name().to_owned(),
            nesting: relative.split('.').map(str::to_owned).collect(),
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
    let defaults = service_defaults(service).map_err(|source| ContractError::ServiceDefaults {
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
        return Err(ContractError::UnsupportedExchangePattern { op: id, pattern });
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
        at_least_once: options.delivery() == Delivery::AtLeastOnce,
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

fn is_deprecated(method: &MethodDescriptor) -> bool {
    let deprecated = |options: DynamicMessage| {
        options
            .get_field_by_name("deprecated")
            .is_some_and(|value| value.as_bool() == Some(true))
    };
    deprecated(method.options()) || deprecated(method.parent_service().options())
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
    let mut holder = request.clone();
    for segment in through.split('.').filter(|segment| !segment.is_empty()) {
        let Kind::Message(nested) = singular_field(&holder, segment)?.kind() else {
            return Err(KeyFieldError::NotAMessage {
                field: segment.to_owned(),
            });
        };
        messages.push(segment.to_owned());
        holder = nested;
    }
    Ok(KeyField {
        path: path.to_owned(),
        messages,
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

/// The `(ostrel.op)` options of an rpc; all fields unset when it sets none.
///
/// The options are read by their field numbers in Ostrel's own `ostrel/options.proto`, whatever the
/// contract's copy of that file declares under them.
fn read_op_options(method: &MethodDescriptor) -> Result<OpOptions, DecodeError> {
    extension_of(
        &method.options(),
        &OSTREL_OPTIONS.method_options,
        &OSTREL_OPTIONS.op,
    )
}

/// The `(ostrel.service_defaults)` options of a service, read like [`read_op_options`].
fn service_defaults(service: &ServiceDescriptor) -> Result<OpOptions, DecodeError> {
    extension_of(
        &service.options(),
        &OSTREL_OPTIONS.service_options,
        &OSTREL_OPTIONS.service_defaults,
    )
}

const OP_OPTION: &str = "ostrel.op";
const SERVICE_DEFAULTS_OPTION: &str = "ostrel.service_defaults";

/// The `OpOptions` an options message holds under `extension`'s field number, read against Ostrel's own
/// descriptors so a contract's own copy of `ostrel/options.proto` cannot rename them.
fn extension_of(
    options: &DynamicMessage,
    container: &MessageDescriptor,
    extension: &ExtensionDescriptor,
) -> Result<OpOptions, DecodeError> {
    DynamicMessage::decode(container.clone(), options.encode_to_vec().as_slice())?
        .get_extension(extension)
        .as_message()
        .map(DynamicMessage::transcode_to)
        .transpose()
        .map(Option::unwrap_or_default)
}

/// Ostrel's own descriptors of the option messages and of the two extensions that carry them.
struct OstrelOptions {
    method_options: MessageDescriptor,
    service_options: MessageDescriptor,
    op: ExtensionDescriptor,
    service_defaults: ExtensionDescriptor,
}

static OSTREL_OPTIONS: LazyLock<OstrelOptions> = LazyLock::new(ostrel_options);

#[expect(
    clippy::expect_used,
    reason = "the descriptor set is generated at build time from ostrel/options.proto and its imports"
)]
fn ostrel_options() -> OstrelOptions {
    let pool = DescriptorPool::decode(FILE_DESCRIPTOR_SET)
        .expect("the descriptor set Ostrel was compiled from decodes");
    let message = |name: &str| {
        pool.get_message_by_name(name)
            .expect("Ostrel's descriptor set includes descriptor.proto")
    };
    let extension = |name: &str| {
        pool.get_extension_by_name(name)
            .expect("Ostrel's descriptor set includes ostrel/options.proto")
    };
    OstrelOptions {
        method_options: message("google.protobuf.MethodOptions"),
        service_options: message("google.protobuf.ServiceOptions"),
        op: extension(OP_OPTION),
        service_defaults: extension(SERVICE_DEFAULTS_OPTION),
    }
}

#[cfg(test)]
#[path = "contract_test.rs"]
mod contract_test;
