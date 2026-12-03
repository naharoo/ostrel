use std::fmt;

use prost_reflect::{Cardinality, FieldDescriptor, Kind};

/// A field's type as the breaking-change rules compare it: by kind and, for messages and enums, by full name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldType {
    Scalar(ScalarType),
    Message(String),
    Enum(String),
    Map {
        key: Box<FieldType>,
        value: Box<FieldType>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarType {
    Double,
    Float,
    Int32,
    Int64,
    Uint32,
    Uint64,
    Sint32,
    Sint64,
    Fixed32,
    Fixed64,
    Sfixed32,
    Sfixed64,
    Bool,
    String,
    Bytes,
}

/// Whether a field holds one value, with or without explicit presence, or many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldCardinality {
    /// One value without presence: a proto3 scalar or enum without `optional`.
    Singular,
    /// One value with explicit presence: `optional`, a message, or a oneof member.
    Optional,
    /// A proto2 `required` field.
    Required,
    Repeated,
    Map,
}

/// The oneof a field belongs to; the synthetic oneof of a proto3 `optional` field does not count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OneofMembership {
    Outside,
    Member(String),
}

impl FieldType {
    pub(crate) fn of(field: &FieldDescriptor) -> Self {
        let kind = field.kind();
        match kind.as_message().filter(|_| field.is_map()) {
            Some(entry) => Self::Map {
                key: Box::new(Self::of(&entry.map_entry_key_field())),
                value: Box::new(Self::of(&entry.map_entry_value_field())),
            },
            None => Self::of_kind(&kind),
        }
    }

    fn of_kind(kind: &Kind) -> Self {
        match kind {
            Kind::Double => Self::Scalar(ScalarType::Double),
            Kind::Float => Self::Scalar(ScalarType::Float),
            Kind::Int32 => Self::Scalar(ScalarType::Int32),
            Kind::Int64 => Self::Scalar(ScalarType::Int64),
            Kind::Uint32 => Self::Scalar(ScalarType::Uint32),
            Kind::Uint64 => Self::Scalar(ScalarType::Uint64),
            Kind::Sint32 => Self::Scalar(ScalarType::Sint32),
            Kind::Sint64 => Self::Scalar(ScalarType::Sint64),
            Kind::Fixed32 => Self::Scalar(ScalarType::Fixed32),
            Kind::Fixed64 => Self::Scalar(ScalarType::Fixed64),
            Kind::Sfixed32 => Self::Scalar(ScalarType::Sfixed32),
            Kind::Sfixed64 => Self::Scalar(ScalarType::Sfixed64),
            Kind::Bool => Self::Scalar(ScalarType::Bool),
            Kind::String => Self::Scalar(ScalarType::String),
            Kind::Bytes => Self::Scalar(ScalarType::Bytes),
            Kind::Message(message) => Self::Message(message.full_name().to_owned()),
            Kind::Enum(enumeration) => Self::Enum(enumeration.full_name().to_owned()),
        }
    }
}

impl fmt::Display for FieldType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scalar(scalar) => write!(f, "{scalar}"),
            Self::Message(name) | Self::Enum(name) => f.write_str(name),
            Self::Map { key, value } => write!(f, "map<{key}, {value}>"),
        }
    }
}

impl ScalarType {
    fn keyword(self) -> &'static str {
        match self {
            Self::Double => "double",
            Self::Float => "float",
            Self::Int32 => "int32",
            Self::Int64 => "int64",
            Self::Uint32 => "uint32",
            Self::Uint64 => "uint64",
            Self::Sint32 => "sint32",
            Self::Sint64 => "sint64",
            Self::Fixed32 => "fixed32",
            Self::Fixed64 => "fixed64",
            Self::Sfixed32 => "sfixed32",
            Self::Sfixed64 => "sfixed64",
            Self::Bool => "bool",
            Self::String => "string",
            Self::Bytes => "bytes",
        }
    }
}

impl fmt::Display for ScalarType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.keyword())
    }
}

impl FieldCardinality {
    pub(crate) fn of(field: &FieldDescriptor) -> Self {
        if field.is_map() {
            Self::Map
        } else if field.is_list() {
            Self::Repeated
        } else if field.cardinality() == Cardinality::Required {
            Self::Required
        } else if field.supports_presence() {
            Self::Optional
        } else {
            Self::Singular
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Singular => "singular",
            Self::Optional => "optional",
            Self::Required => "required",
            Self::Repeated => "repeated",
            Self::Map => "map",
        }
    }
}

impl fmt::Display for FieldCardinality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.word())
    }
}

impl OneofMembership {
    pub(crate) fn of(field: &FieldDescriptor) -> Self {
        field
            .containing_oneof()
            .filter(|oneof| !oneof.is_synthetic())
            .map_or(Self::Outside, |oneof| Self::Member(oneof.name().to_owned()))
    }
}

impl fmt::Display for OneofMembership {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Outside => f.write_str("no oneof"),
            Self::Member(name) => write!(f, "oneof `{name}`"),
        }
    }
}

#[cfg(test)]
#[path = "field_type_test.rs"]
mod field_type_test;
