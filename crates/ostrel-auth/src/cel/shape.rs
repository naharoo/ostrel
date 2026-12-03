use prost_reflect::{FieldDescriptor, Kind, MessageDescriptor};

use super::environment::ResultType;
use super::value::{CALL_FIELDS, OP_FIELDS};

const TIMESTAMP_MESSAGE: &str = "google.protobuf.Timestamp";
const DURATION_MESSAGE: &str = "google.protobuf.Duration";

/// What the checker knows about a value's type before evaluation; [`Shape::Dyn`] when nothing is known.
///
/// It mirrors how values are bound at evaluation: identities and messages are maps keyed by field name, enums are
/// ints, `google.protobuf.Timestamp` and `Duration` are CEL timestamps and durations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shape {
    Dyn,
    Bool,
    Int,
    Uint,
    Double,
    String,
    Bytes,
    Null,
    Timestamp,
    Duration,
    Type,
    List(Box<Shape>),
    Map(Box<Shape>, Box<Shape>),
    Object(ObjectShape),
    Message(MessageDescriptor),
}

/// The fixed structure of an identity variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObjectShape {
    Client,
    Op,
    Call,
    Caller,
}

impl Shape {
    pub(crate) fn string_map(value: Shape) -> Self {
        Self::Map(Box::new(Self::String), Box::new(value))
    }

    pub(crate) fn of_field(field: &FieldDescriptor) -> Self {
        let kind = field.kind();
        if let Some(entry) = kind.as_message().filter(|_| field.is_map()) {
            Self::Map(
                Box::new(Self::of_kind(&entry.map_entry_key_field().kind())),
                Box::new(Self::of_kind(&entry.map_entry_value_field().kind())),
            )
        } else if field.is_list() {
            Self::List(Box::new(Self::of_kind(&field.kind())))
        } else {
            Self::of_kind(&field.kind())
        }
    }

    fn of_kind(kind: &Kind) -> Self {
        match kind {
            Kind::Double | Kind::Float => Self::Double,
            Kind::Int32
            | Kind::Int64
            | Kind::Sint32
            | Kind::Sint64
            | Kind::Sfixed32
            | Kind::Sfixed64
            | Kind::Enum(_) => Self::Int,
            Kind::Uint32 | Kind::Uint64 | Kind::Fixed32 | Kind::Fixed64 => Self::Uint,
            Kind::Bool => Self::Bool,
            Kind::String => Self::String,
            Kind::Bytes => Self::Bytes,
            Kind::Message(message) => match message.full_name() {
                TIMESTAMP_MESSAGE => Self::Timestamp,
                DURATION_MESSAGE => Self::Duration,
                _ => Self::Message(message.clone()),
            },
        }
    }

    /// The type name used in error messages.
    pub(crate) fn name(&self) -> String {
        match self {
            Self::Dyn => "dyn".to_owned(),
            Self::Bool => "bool".to_owned(),
            Self::Int => "int".to_owned(),
            Self::Uint => "uint".to_owned(),
            Self::Double => "double".to_owned(),
            Self::String => "string".to_owned(),
            Self::Bytes => "bytes".to_owned(),
            Self::Null => "null".to_owned(),
            Self::Timestamp => "timestamp".to_owned(),
            Self::Duration => "duration".to_owned(),
            Self::Type => "type".to_owned(),
            Self::List(_) => "list".to_owned(),
            Self::Map(..) | Self::Object(_) => "map".to_owned(),
            Self::Message(message) => message.full_name().to_owned(),
        }
    }

    /// Whether a value of this shape may be a result of `result_type`; [`Shape::Dyn`] always may.
    pub(crate) fn may_be(&self, result_type: ResultType) -> bool {
        match (result_type, self) {
            (_, Self::Dyn)
            | (ResultType::Bool, Self::Bool)
            | (ResultType::String, Self::String)
            | (ResultType::Attribute, Self::String | Self::Bool | Self::Int) => true,
            (ResultType::Attribute, Self::List(element)) => {
                matches!(**element, Self::String | Self::Dyn)
            }
            _ => false,
        }
    }

    /// The common shape of several values, [`Shape::Dyn`] when they differ or there are none.
    pub(crate) fn common<I: IntoIterator<Item = Shape>>(shapes: I) -> Self {
        let mut shapes = shapes.into_iter();
        let Some(first) = shapes.next() else {
            return Self::Dyn;
        };
        if shapes.all(|shape| shape == first) {
            first
        } else {
            Self::Dyn
        }
    }
}

impl ObjectShape {
    pub(crate) fn field(self, name: &str) -> Option<Shape> {
        match (self, name) {
            (Self::Op, _) => OP_FIELDS.contains(&name).then_some(Shape::String),
            (Self::Call, _) => CALL_FIELDS.contains(&name).then_some(Shape::String),
            (Self::Client, "id") | (Self::Caller, "tenant" | "scope") => Some(Shape::String),
            (Self::Client, "labels") => Some(Shape::string_map(Shape::String)),
            (Self::Caller, "client") => Some(Shape::Object(Self::Client)),
            (Self::Caller, "user") => Some(Shape::string_map(Shape::Dyn)),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "shape_test.rs"]
mod shape_test;
