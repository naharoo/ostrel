use std::fmt;

use ostrel_proto::identifiers::OpId;
use prost_reflect::{
    EnumDescriptor, EnumValueDescriptor, FieldDescriptor, MessageDescriptor, ServiceDescriptor,
};

/// Where in a contract a problem is, written with descriptor element names: a message, enum or service by
/// its full name (`acme.orders.v1.Order`), a field by its message and name (`acme.orders.v1.Order.id`), an
/// enum value by its enum and name (`acme.orders.v1.State.STATE_OPEN`, unlike protobuf, which scopes enum
/// values next to their enum), an op by its `OpId` (`acme.orders.v1.Orders/Create`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementPath(String);

impl ElementPath {
    pub(crate) fn message(message: &MessageDescriptor) -> Self {
        Self(message.full_name().to_owned())
    }

    pub(crate) fn field(field: &FieldDescriptor) -> Self {
        Self(field.full_name().to_owned())
    }

    pub(crate) fn enumeration(enumeration: &EnumDescriptor) -> Self {
        Self(enumeration.full_name().to_owned())
    }

    pub(crate) fn enum_value(value: &EnumValueDescriptor) -> Self {
        Self(format!(
            "{}.{}",
            value.parent_enum().full_name(),
            value.name()
        ))
    }

    pub(crate) fn service(service: &ServiceDescriptor) -> Self {
        Self(service.full_name().to_owned())
    }

    pub(crate) fn op(op: &OpId) -> Self {
        Self(op.to_string())
    }

    #[cfg(test)]
    pub(crate) fn literal(text: &str) -> Self {
        Self(text.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ElementPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
#[path = "element_path_test.rs"]
mod element_path_test;
