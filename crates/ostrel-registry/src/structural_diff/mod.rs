//! The structural difference between two revisions of a contract: the messages, fields, enums, enum values,
//! services, ops and options one revision has and the other has not, or has differently.
//!
//! The difference is a pure function of the two descriptor pools. An element added or removed with its parent
//! shows once, under the parent: a new message does not list its fields. Elements are matched by what a wire
//! peer matches them by: a field by its number within its message, an enum value by its number within its enum,
//! everything else by its full name.

use std::collections::BTreeMap;

use ostrel_proto::identifiers::ContractPackage;
use prost_reflect::prost::Message;
use prost_reflect::{
    Cardinality, DescriptorPool, DynamicMessage, EnumDescriptor, FieldDescriptor, Kind,
    MessageDescriptor, MethodDescriptor, ServiceDescriptor,
};

/// What kind of element of a contract a change concerns, in the order a diff lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ElementKind {
    Message,
    Field,
    Enum,
    EnumValue,
    Service,
    Op,
    /// The options of an op or of a service: the standard ones and the Ostrel ones.
    Option,
}

impl ElementKind {
    /// The name the Admin API shows.
    pub fn name(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Field => "field",
            Self::Enum => "enum",
            Self::EnumValue => "enum_value",
            Self::Service => "service",
            Self::Op => "op",
            Self::Option => "option",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeKind {
    Added,
    Removed,
    Changed,
}

impl ChangeKind {
    /// The name the Admin API shows.
    pub fn name(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Removed => "removed",
            Self::Changed => "changed",
        }
    }
}

/// One element that differs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct StructuralChange {
    pub element: ElementKind,
    /// The full name of the element, in the new revision where it still exists there: `package.Message`,
    /// `package.Message.field`, `package.Enum.VALUE`, `package.Service`, an op id.
    pub name: String,
    pub change: ChangeKind,
    /// What changed, for a changed element.
    pub detail: Option<String>,
}

/// Every difference between two revisions, in `ElementKind`, name and `ChangeKind` order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StructuralDiff {
    changes: Vec<StructuralChange>,
}

impl StructuralDiff {
    /// The diff of `changes`, put in order.
    pub fn new(mut changes: Vec<StructuralChange>) -> Self {
        changes.sort();
        Self { changes }
    }

    pub fn changes(&self) -> &[StructuralChange] {
        &self.changes
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

/// What differs between `old` and `new`, among the elements of `package`.
pub fn structural_diff(
    old: &DescriptorPool,
    new: &DescriptorPool,
    package: &ContractPackage,
) -> StructuralDiff {
    let mut changes = Vec::new();
    let package = package.as_str();
    compare_messages(old, new, package, &mut changes);
    compare_enums(old, new, package, &mut changes);
    compare_services(old, new, package, &mut changes);
    StructuralDiff::new(changes)
}

fn by_name<T>(items: impl Iterator<Item = T>, name: impl Fn(&T) -> String) -> BTreeMap<String, T> {
    items.map(|item| (name(&item), item)).collect()
}

fn change(
    element: ElementKind,
    name: &str,
    change: ChangeKind,
    detail: Option<String>,
) -> StructuralChange {
    StructuralChange {
        element,
        name: name.to_owned(),
        change,
        detail,
    }
}

fn messages_of(pool: &DescriptorPool, package: &str) -> BTreeMap<String, MessageDescriptor> {
    by_name(
        pool.all_messages()
            .filter(|message| message.package_name() == package && !message.is_map_entry()),
        |message| message.full_name().to_owned(),
    )
}

fn compare_messages(
    old: &DescriptorPool,
    new: &DescriptorPool,
    package: &str,
    changes: &mut Vec<StructuralChange>,
) {
    let old_messages = messages_of(old, package);
    let new_messages = messages_of(new, package);
    for name in old_messages
        .keys()
        .filter(|name| !new_messages.contains_key(*name))
    {
        changes.push(change(
            ElementKind::Message,
            name,
            ChangeKind::Removed,
            None,
        ));
    }
    for (name, new_message) in &new_messages {
        match old_messages.get(name) {
            None => changes.push(change(ElementKind::Message, name, ChangeKind::Added, None)),
            Some(old_message) => compare_fields(old_message, new_message, changes),
        }
    }
}

fn fields_of(message: &MessageDescriptor) -> BTreeMap<u32, FieldDescriptor> {
    message
        .fields()
        .map(|field| (field.number(), field))
        .collect()
}

fn compare_fields(
    old: &MessageDescriptor,
    new: &MessageDescriptor,
    changes: &mut Vec<StructuralChange>,
) {
    let old_fields = fields_of(old);
    let new_fields = fields_of(new);
    for (number, field) in &old_fields {
        if !new_fields.contains_key(number) {
            changes.push(change(
                ElementKind::Field,
                field.full_name(),
                ChangeKind::Removed,
                None,
            ));
        }
    }
    for (number, new_field) in &new_fields {
        match old_fields.get(number) {
            None => changes.push(change(
                ElementKind::Field,
                new_field.full_name(),
                ChangeKind::Added,
                None,
            )),
            Some(old_field) => {
                if let Some(detail) = field_difference(old_field, new_field) {
                    changes.push(change(
                        ElementKind::Field,
                        new_field.full_name(),
                        ChangeKind::Changed,
                        Some(detail),
                    ));
                }
            }
        }
    }
}

fn type_text(kind: &Kind) -> String {
    let name = match kind {
        Kind::Message(message) => return message.full_name().to_owned(),
        Kind::Enum(enumeration) => return enumeration.full_name().to_owned(),
        Kind::Double => "double",
        Kind::Float => "float",
        Kind::Int32 => "int32",
        Kind::Int64 => "int64",
        Kind::Uint32 => "uint32",
        Kind::Uint64 => "uint64",
        Kind::Sint32 => "sint32",
        Kind::Sint64 => "sint64",
        Kind::Fixed32 => "fixed32",
        Kind::Fixed64 => "fixed64",
        Kind::Sfixed32 => "sfixed32",
        Kind::Sfixed64 => "sfixed64",
        Kind::Bool => "bool",
        Kind::String => "string",
        Kind::Bytes => "bytes",
    };
    name.to_owned()
}

fn cardinality_text(field: &FieldDescriptor) -> &'static str {
    match field.cardinality() {
        Cardinality::Optional => "optional",
        Cardinality::Required => "required",
        Cardinality::Repeated => "repeated",
    }
}

/// What changed of a field, one sentence per aspect, or `None` when it did not change.
fn field_difference(old: &FieldDescriptor, new: &FieldDescriptor) -> Option<String> {
    let mut differences = Vec::new();
    if old.name() != new.name() {
        differences.push(format!(
            "the field number {} was renamed from `{}` to `{}`",
            new.number(),
            old.name(),
            new.name()
        ));
    }
    let (old_type, new_type) = (type_text(&old.kind()), type_text(&new.kind()));
    if old_type != new_type {
        differences.push(format!("the type changed from {old_type} to {new_type}"));
    }
    if cardinality_text(old) != cardinality_text(new) {
        differences.push(format!(
            "the cardinality changed from {} to {}",
            cardinality_text(old),
            cardinality_text(new)
        ));
    }
    (!differences.is_empty()).then(|| differences.join("; "))
}

fn enums_of(pool: &DescriptorPool, package: &str) -> BTreeMap<String, EnumDescriptor> {
    by_name(
        pool.all_enums()
            .filter(|enumeration| enumeration.package_name() == package),
        |enumeration| enumeration.full_name().to_owned(),
    )
}

fn compare_enums(
    old: &DescriptorPool,
    new: &DescriptorPool,
    package: &str,
    changes: &mut Vec<StructuralChange>,
) {
    let old_enums = enums_of(old, package);
    let new_enums = enums_of(new, package);
    for name in old_enums
        .keys()
        .filter(|name| !new_enums.contains_key(*name))
    {
        changes.push(change(ElementKind::Enum, name, ChangeKind::Removed, None));
    }
    for (name, new_enum) in &new_enums {
        match old_enums.get(name) {
            None => changes.push(change(ElementKind::Enum, name, ChangeKind::Added, None)),
            Some(old_enum) => compare_values(old_enum, new_enum, changes),
        }
    }
}

fn compare_values(old: &EnumDescriptor, new: &EnumDescriptor, changes: &mut Vec<StructuralChange>) {
    let value_name =
        |enumeration: &EnumDescriptor, name: &str| format!("{}.{name}", enumeration.full_name());
    let old_values: BTreeMap<i32, String> = old
        .values()
        .map(|value| (value.number(), value.name().to_owned()))
        .collect();
    let new_values: BTreeMap<i32, String> = new
        .values()
        .map(|value| (value.number(), value.name().to_owned()))
        .collect();
    for (number, name) in &old_values {
        if !new_values.contains_key(number) {
            changes.push(change(
                ElementKind::EnumValue,
                &value_name(old, name),
                ChangeKind::Removed,
                None,
            ));
        }
    }
    for (number, name) in &new_values {
        match old_values.get(number) {
            None => changes.push(change(
                ElementKind::EnumValue,
                &value_name(new, name),
                ChangeKind::Added,
                None,
            )),
            Some(old_name) if old_name != name => changes.push(change(
                ElementKind::EnumValue,
                &value_name(new, name),
                ChangeKind::Changed,
                Some(format!(
                    "the value number {number} was renamed from `{old_name}` to `{name}`"
                )),
            )),
            Some(_) => {}
        }
    }
}

fn services_of(pool: &DescriptorPool, package: &str) -> BTreeMap<String, ServiceDescriptor> {
    by_name(
        pool.services()
            .filter(|service| service.package_name() == package),
        |service| service.full_name().to_owned(),
    )
}

fn compare_services(
    old: &DescriptorPool,
    new: &DescriptorPool,
    package: &str,
    changes: &mut Vec<StructuralChange>,
) {
    let old_services = services_of(old, package);
    let new_services = services_of(new, package);
    for name in old_services
        .keys()
        .filter(|name| !new_services.contains_key(*name))
    {
        changes.push(change(
            ElementKind::Service,
            name,
            ChangeKind::Removed,
            None,
        ));
    }
    for (name, new_service) in &new_services {
        match old_services.get(name) {
            None => changes.push(change(ElementKind::Service, name, ChangeKind::Added, None)),
            Some(old_service) => {
                compare_options(
                    name,
                    &old_service.options(),
                    &new_service.options(),
                    changes,
                );
                compare_ops(old_service, new_service, changes);
            }
        }
    }
}

fn compare_options(
    name: &str,
    old: &DynamicMessage,
    new: &DynamicMessage,
    changes: &mut Vec<StructuralChange>,
) {
    let (old, new) = (old.encode_to_vec(), new.encode_to_vec());
    if old == new {
        return;
    }
    let kind = match (old.is_empty(), new.is_empty()) {
        (true, _) => ChangeKind::Added,
        (false, true) => ChangeKind::Removed,
        (false, false) => ChangeKind::Changed,
    };
    changes.push(change(ElementKind::Option, name, kind, None));
}

fn op_name(method: &MethodDescriptor) -> String {
    format!("{}/{}", method.parent_service().full_name(), method.name())
}

fn ops_of(service: &ServiceDescriptor) -> BTreeMap<String, MethodDescriptor> {
    by_name(service.methods(), op_name)
}

fn streaming_text(method: &MethodDescriptor) -> &'static str {
    match (method.is_client_streaming(), method.is_server_streaming()) {
        (false, false) => "unary",
        (false, true) => "server streaming",
        (true, false) => "client streaming",
        (true, true) => "bidirectional streaming",
    }
}

fn op_difference(old: &MethodDescriptor, new: &MethodDescriptor) -> Option<String> {
    let mut differences = Vec::new();
    let types = |method: &MethodDescriptor| {
        (
            method.input().full_name().to_owned(),
            method.output().full_name().to_owned(),
        )
    };
    if types(old) != types(new) {
        let ((old_request, old_response), (new_request, new_response)) = (types(old), types(new));
        differences.push(format!(
            "the types changed from ({old_request}, {old_response}) to ({new_request}, {new_response})"
        ));
    }
    if streaming_text(old) != streaming_text(new) {
        differences.push(format!(
            "the streaming changed from {} to {}",
            streaming_text(old),
            streaming_text(new)
        ));
    }
    (!differences.is_empty()).then(|| differences.join("; "))
}

fn compare_ops(
    old: &ServiceDescriptor,
    new: &ServiceDescriptor,
    changes: &mut Vec<StructuralChange>,
) {
    let old_ops = ops_of(old);
    let new_ops = ops_of(new);
    for name in old_ops.keys().filter(|name| !new_ops.contains_key(*name)) {
        changes.push(change(ElementKind::Op, name, ChangeKind::Removed, None));
    }
    for (name, new_op) in &new_ops {
        let Some(old_op) = old_ops.get(name) else {
            changes.push(change(ElementKind::Op, name, ChangeKind::Added, None));
            continue;
        };
        if let Some(detail) = op_difference(old_op, new_op) {
            changes.push(change(
                ElementKind::Op,
                name,
                ChangeKind::Changed,
                Some(detail),
            ));
        }
        compare_options(name, &old_op.options(), &new_op.options(), changes);
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
