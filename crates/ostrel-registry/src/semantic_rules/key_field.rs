use prost_reflect::{Kind, MessageDescriptor};

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::IdempotencyKeySource;

/// The `Idempotency` field holding the key field path, inside the `source` oneof.
const KEY_FIELD_OPTION: &str = "idempotency.key_field";

/// `IDEMPOTENCY_FIELD`: the dotted `key_field` path names, by protobuf field names, singular message fields
/// ending in a singular `string`, `bytes` or integer field of the request message.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let key_source = &op.policy().idempotency.key_source;
    let Some(IdempotencyKeySource::Field(path)) = &key_source.value else {
        return Vec::new();
    };
    key_field_problem(&op.method().input(), path)
        .map(|reason| {
            op.violation(
                SemanticRule::IdempotencyField,
                KEY_FIELD_OPTION,
                key_source.source,
                reason,
            )
        })
        .into_iter()
        .collect()
}

fn key_field_problem(request: &MessageDescriptor, path: &str) -> Option<String> {
    if path.is_empty() {
        return Some("key field path is empty".to_owned());
    }
    if path.split('.').any(str::is_empty) {
        return Some(format!("key field `{path}` has an empty segment"));
    }
    let mut message = request.clone();
    let mut segments = path.split('.').peekable();
    while let Some(segment) = segments.next() {
        let Some(field) = message.get_field_by_name(segment) else {
            return Some(format!(
                "key field `{path}`: `{}` has no field `{segment}`",
                message.full_name()
            ));
        };
        let problem = |what: String| {
            Some(format!(
                "key field `{path}`: `{}` is {what}",
                field.full_name()
            ))
        };
        if field.is_map() {
            return problem("a map".to_owned());
        }
        if field.is_list() {
            return problem("repeated".to_owned());
        }
        let kind = field.kind();
        if segments.peek().is_some() {
            let Kind::Message(next) = kind else {
                return problem(format!("`{}`, not a message", type_name(&kind)));
            };
            message = next;
        } else if !is_key_type(&kind) {
            return problem(format!(
                "`{}`, not a string, bytes or integer field",
                type_name(&kind)
            ));
        }
    }
    None
}

fn is_key_type(kind: &Kind) -> bool {
    match kind {
        Kind::String
        | Kind::Bytes
        | Kind::Int32
        | Kind::Int64
        | Kind::Uint32
        | Kind::Uint64
        | Kind::Sint32
        | Kind::Sint64
        | Kind::Fixed32
        | Kind::Fixed64
        | Kind::Sfixed32
        | Kind::Sfixed64 => true,
        Kind::Double | Kind::Float | Kind::Bool | Kind::Message(_) | Kind::Enum(_) => false,
    }
}

/// The type as `.proto` source spells it: the scalar keyword, or the full name of a message or enum.
fn type_name(kind: &Kind) -> &str {
    match kind {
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
        Kind::Message(message) => message.full_name(),
        Kind::Enum(enumeration) => enumeration.full_name(),
    }
}

#[cfg(test)]
#[path = "key_field_test.rs"]
mod key_field_test;
