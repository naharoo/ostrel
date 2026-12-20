use std::fmt;

use ostrel_gateway_proto::identifiers::OpId;
use prost_reflect::{
    EnumDescriptor, EnumValueDescriptor, FieldDescriptor, MessageDescriptor, MethodDescriptor,
    OneofDescriptor, ServiceDescriptor,
};

use super::{OP_OPTION, SERVICE_DEFAULTS_OPTION};
use crate::op_policy::SourceLayer;

/// Where in a contract a problem is, written with descriptor element names: a message, enum or service by
/// its full name (`acme.orders.v1.Order`), a field by its message and name (`acme.orders.v1.Order.id`), an
/// enum value by its enum and name (`acme.orders.v1.State.STATE_OPEN`, unlike protobuf, which scopes enum
/// values next to their enum), an op by its `OpId` (`acme.orders.v1.Orders/Create`), an option field by its op or
/// service, `#` and the option (`acme.orders.v1.Orders/Create#ostrel.op.retry.retry_on`).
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

    /// An rpc by its service and name, as an op id writes it.
    pub(crate) fn method(method: &MethodDescriptor) -> Self {
        Self(format!(
            "{}/{}",
            method.parent_service().full_name(),
            method.name()
        ))
    }

    pub(crate) fn op(op: &OpId) -> Self {
        Self(op.to_string())
    }

    /// The option `field` (e.g. `retry.retry_on`) in the layer that supplied its value, after `#`: the service's
    /// `(ostrel.service_defaults)` for a service value, otherwise the rpc's `(ostrel.op)`, where an inherited
    /// value is overridden.
    pub fn option(method: &MethodDescriptor, field: &str, source: SourceLayer) -> Self {
        match source {
            SourceLayer::Service => Self::service_option(method.parent_service(), field),
            SourceLayer::Builtin
            | SourceLayer::Cluster
            | SourceLayer::Op
            | SourceLayer::GroupOverride
            | SourceLayer::Caller => Self(format!(
                "{service}/{method}#{OP_OPTION}.{field}",
                service = method.parent_service().full_name(),
                method = method.name()
            )),
        }
    }

    /// The option `field` of a service's `(ostrel.service_defaults)`.
    pub fn service_option(service: &ServiceDescriptor, field: &str) -> Self {
        Self(format!(
            "{}#{SERVICE_DEFAULTS_OPTION}.{field}",
            service.full_name()
        ))
    }

    /// A oneof by its message and name (`acme.orders.v1.Order.choice`).
    pub(crate) fn oneof(oneof: &OneofDescriptor) -> Self {
        Self(format!(
            "{}.{}",
            oneof.parent_message().full_name(),
            oneof.name()
        ))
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
