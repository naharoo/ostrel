//! What a frame a scenario sends may say that the names of the proto cannot (an enum number the proto does not
//! name, and a field left unset), and what it may not say: the one spelling of those two, checked against the
//! descriptor so that the load and the send refuse the same frames.

use prost_reflect::{EnumDescriptor, FieldDescriptor, Kind, MessageDescriptor};
use serde_json::{Map, Number, Value};

const RAW_ENUM: &str = "$raw_enum";
const UNSET: &str = "$unset";

/// A frame that is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RawFormError {
    #[error("`{path}` is no field of `{message}`")]
    UnknownField { path: String, message: String },
    #[error("`{path}` is no enum field, so `$raw_enum` cannot be written on it")]
    NotAnEnum { path: String },
    #[error(
        "`{path}` is `{name}` for {number}: write the name, `$raw_enum` is only for a number the enum does not name"
    )]
    Named {
        path: String,
        name: String,
        number: i32,
    },
    #[error("`$raw_enum` on `{path}` takes one whole number of 32 bits and nothing beside it")]
    MalformedRawEnum { path: String },
    #[error("`$unset` on `{path}` takes `true` and nothing beside it")]
    MalformedUnset { path: String },
    #[error("`{path}` is repeated: `$raw_enum` is written on one element of it, not on the field")]
    RawEnumOnAList { path: String },
    #[error(
        "`$unset` on `{path}`: a field with no presence is encoded the same unset as at its default, so write its default or leave the key out"
    )]
    UnsetWithoutPresence { path: String },
    #[error(
        "`$unset` on `{path}`: an element of a repeated field or a value of a map cannot be unset, leave it out"
    )]
    UnsetOfAnElement { path: String },
    #[error(
        "`{path}` is `{name}` for {number}: write the name, a bare number is not accepted on an enum field"
    )]
    BareNumberNamed {
        path: String,
        name: String,
        number: i32,
    },
    #[error(
        "`{path}` holds the bare number {number}: write `{{$raw_enum: {number}}}` for a number the enum does not name"
    )]
    BareNumber { path: String, number: String },
    #[error(
        "`{path}` is `{name}`, which the enum `{enum_name}` does not name: write the name of a value, or `{{$raw_enum: N}}` for a number it does not name"
    )]
    UnknownEnumName {
        path: String,
        name: String,
        enum_name: String,
    },
}

/// Whether `value` holds a raw form anywhere, as a key of an object at any depth.
pub fn holds_a_form(value: &Value) -> bool {
    match value {
        Value::Object(members) => {
            members.contains_key(RAW_ENUM)
                || members.contains_key(UNSET)
                || members.values().any(holds_a_form)
        }
        Value::Array(elements) => elements.iter().any(holds_a_form),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

/// `frame` with each raw form resolved: a raw enum as its number, an unset field removed.
pub fn resolve(descriptor: &MessageDescriptor, frame: &Value) -> Result<Value, RawFormError> {
    message(descriptor, frame, "")
}

fn message(
    descriptor: &MessageDescriptor,
    value: &Value,
    prefix: &str,
) -> Result<Value, RawFormError> {
    let Value::Object(members) = value else {
        return Ok(value.clone());
    };
    let mut kept = Map::new();
    for (name, member) in members {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let field = descriptor
            .get_field_by_json_name(name)
            .or_else(|| descriptor.get_field_by_name(name))
            .ok_or_else(|| RawFormError::UnknownField {
                path: path.clone(),
                message: descriptor.full_name().to_owned(),
            })?;
        if let Some(resolved) = field_value(&field, member, &path)? {
            kept.insert(name.clone(), resolved);
        }
    }
    Ok(Value::Object(kept))
}

fn field_value(
    field: &FieldDescriptor,
    member: &Value,
    path: &str,
) -> Result<Option<Value>, RawFormError> {
    if field.is_map() {
        let (Kind::Message(entry), Value::Object(entries)) = (field.kind(), member) else {
            return Ok(Some(member.clone()));
        };
        let value_kind = entry.map_entry_value_field().kind();
        let mut kept = Map::new();
        for (key, value) in entries {
            kept.insert(
                key.clone(),
                element(&value_kind, value, &format!("{path}[{key}]"))?,
            );
        }
        return Ok(Some(Value::Object(kept)));
    }
    if field.is_list() {
        let Value::Array(elements) = member else {
            return match Form::of(member) {
                Some(form) => Err(form.refused_on_a_list(path)),
                None => Ok(Some(member.clone())),
            };
        };
        let kind = field.kind();
        let resolved = elements
            .iter()
            .enumerate()
            .map(|(index, value)| element(&kind, value, &format!("{path}[{index}]")))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(Some(Value::Array(resolved)));
    }
    match Form::of(member) {
        Some(Form::RawEnum(members)) => raw_enum(&field.kind(), members, path).map(Some),
        Some(Form::Unset(members)) => {
            unset_shape(members, path)?;
            if field.supports_presence() {
                Ok(None)
            } else {
                Err(RawFormError::UnsetWithoutPresence {
                    path: path.to_owned(),
                })
            }
        }
        None => value(&field.kind(), member, path).map(Some),
    }
}

fn element(kind: &Kind, member: &Value, path: &str) -> Result<Value, RawFormError> {
    match Form::of(member) {
        Some(Form::RawEnum(members)) => raw_enum(kind, members, path),
        Some(Form::Unset(members)) => {
            unset_shape(members, path)?;
            Err(RawFormError::UnsetOfAnElement {
                path: path.to_owned(),
            })
        }
        None => value(kind, member, path),
    }
}

fn value(kind: &Kind, member: &Value, path: &str) -> Result<Value, RawFormError> {
    match kind {
        Kind::Message(descriptor) => message(descriptor, member, path),
        Kind::Enum(descriptor) => {
            checked_enum(descriptor, member, path)?;
            Ok(member.clone())
        }
        Kind::Double
        | Kind::Float
        | Kind::Int32
        | Kind::Int64
        | Kind::Uint32
        | Kind::Uint64
        | Kind::Sint32
        | Kind::Sint64
        | Kind::Fixed32
        | Kind::Fixed64
        | Kind::Sfixed32
        | Kind::Sfixed64
        | Kind::Bool
        | Kind::String
        | Kind::Bytes => Ok(member.clone()),
    }
}

/// An enum value is a name the enum has: a number is written as `$raw_enum`, so that no frame carries one the
/// enum names by another spelling. A string that starts with `$` is a capture the runner fills before it sends.
fn checked_enum(
    descriptor: &EnumDescriptor,
    member: &Value,
    path: &str,
) -> Result<(), RawFormError> {
    match member {
        Value::Number(number) => Err(bare_number(descriptor, number, path)),
        Value::String(name)
            if !name.starts_with('$') && descriptor.get_value_by_name(name).is_none() =>
        {
            Err(RawFormError::UnknownEnumName {
                path: path.to_owned(),
                name: name.clone(),
                enum_name: descriptor.full_name().to_owned(),
            })
        }
        Value::Null | Value::Bool(_) | Value::String(_) | Value::Array(_) | Value::Object(_) => {
            Ok(())
        }
    }
}

fn bare_number(descriptor: &EnumDescriptor, number: &Number, path: &str) -> RawFormError {
    let named = number
        .as_i64()
        .and_then(|number| i32::try_from(number).ok())
        .and_then(|number| descriptor.get_value(number));
    match named {
        Some(value) => RawFormError::BareNumberNamed {
            path: path.to_owned(),
            name: value.name().to_owned(),
            number: value.number(),
        },
        None => RawFormError::BareNumber {
            path: path.to_owned(),
            number: number.to_string(),
        },
    }
}

fn raw_enum(kind: &Kind, members: &Map<String, Value>, path: &str) -> Result<Value, RawFormError> {
    let Kind::Enum(enum_type) = kind else {
        return Err(RawFormError::NotAnEnum {
            path: path.to_owned(),
        });
    };
    let number = members
        .get(RAW_ENUM)
        .filter(|_| members.len() == 1)
        .and_then(Value::as_i64)
        .and_then(|number| i32::try_from(number).ok())
        .ok_or_else(|| RawFormError::MalformedRawEnum {
            path: path.to_owned(),
        })?;
    match enum_type.get_value(number) {
        Some(value) => Err(RawFormError::Named {
            path: path.to_owned(),
            name: value.name().to_owned(),
            number,
        }),
        None => Ok(Value::from(number)),
    }
}

fn unset_shape(members: &Map<String, Value>, path: &str) -> Result<(), RawFormError> {
    if members.len() == 1 && members.get(UNSET) == Some(&Value::Bool(true)) {
        Ok(())
    } else {
        Err(RawFormError::MalformedUnset {
            path: path.to_owned(),
        })
    }
}

enum Form<'a> {
    RawEnum(&'a Map<String, Value>),
    Unset(&'a Map<String, Value>),
}

impl<'a> Form<'a> {
    fn of(value: &'a Value) -> Option<Self> {
        let members = value.as_object()?;
        if members.contains_key(RAW_ENUM) {
            Some(Self::RawEnum(members))
        } else if members.contains_key(UNSET) {
            Some(Self::Unset(members))
        } else {
            None
        }
    }

    fn refused_on_a_list(&self, path: &str) -> RawFormError {
        let path = path.to_owned();
        match self {
            Self::RawEnum(_) => RawFormError::RawEnumOnAList { path },
            Self::Unset(_) => RawFormError::UnsetWithoutPresence { path },
        }
    }
}

#[cfg(test)]
#[path = "raw_forms_test.rs"]
mod raw_forms_test;
