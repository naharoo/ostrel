//! What a frame a scenario sends may say that the names of the proto cannot: an enum number the proto does not
//! name, and a field left unset.

use prost_reflect::{FieldDescriptor, Kind, MessageDescriptor};
use serde_json::{Map, Value};

const RAW_ENUM: &str = "$raw_enum";
const UNSET: &str = "$unset";

/// A raw form that is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RawFormError {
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
    #[error(
        "`{path}` is repeated or a map: `$raw_enum` and `$unset` are written on a singular field only"
    )]
    NotSingular { path: String },
}

/// `frame` with each raw form resolved: a raw enum as its number, an unset field removed.
pub fn resolve(descriptor: &MessageDescriptor, frame: &Value) -> Result<Value, RawFormError> {
    resolved(descriptor, frame, "")
}

fn resolved(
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
        let Some(field) = descriptor.get_field_by_name(name) else {
            kept.insert(name.clone(), member.clone());
            continue;
        };
        if field.is_list() || field.is_map() {
            if holds_a_raw_form(member) {
                return Err(RawFormError::NotSingular { path });
            }
            kept.insert(name.clone(), member.clone());
            continue;
        }
        if let Some(form) = Form::of(member) {
            if let Some(number) = form.resolve(&field, &path)? {
                kept.insert(name.clone(), number);
            }
            continue;
        }
        let value = match field.kind() {
            Kind::Message(message) => resolved(&message, member, &path)?,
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
            | Kind::Bytes
            | Kind::Enum(_) => member.clone(),
        };
        kept.insert(name.clone(), value);
    }
    Ok(Value::Object(kept))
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

    fn resolve(&self, field: &FieldDescriptor, path: &str) -> Result<Option<Value>, RawFormError> {
        match self {
            Self::RawEnum(members) => {
                let Kind::Enum(enum_type) = field.kind() else {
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
                    None => Ok(Some(Value::from(number))),
                }
            }
            Self::Unset(members) => {
                if members.len() == 1 && members.get(UNSET) == Some(&Value::Bool(true)) {
                    Ok(None)
                } else {
                    Err(RawFormError::MalformedUnset {
                        path: path.to_owned(),
                    })
                }
            }
        }
    }
}

fn holds_a_raw_form(value: &Value) -> bool {
    match value {
        Value::Object(members) => {
            members.contains_key(RAW_ENUM)
                || members.contains_key(UNSET)
                || members.values().any(holds_a_raw_form)
        }
        Value::Array(elements) => elements.iter().any(holds_a_raw_form),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

#[cfg(test)]
#[path = "raw_forms_test.rs"]
mod raw_forms_test;
