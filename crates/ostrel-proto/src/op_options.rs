//! The Ostrel options of a contract's rpcs and services, read by their field numbers in Ostrel's own
//! `ostrel/options.proto`.

use std::sync::LazyLock;

use crate::ostrel::{FILE_DESCRIPTOR_SET, OpOptions};
use prost_reflect::prost::{DecodeError, Message as _};
use prost_reflect::{
    DescriptorPool, DynamicMessage, ExtensionDescriptor, MessageDescriptor, MethodDescriptor,
    ServiceDescriptor, Value,
};

/// The extension holding an rpc's options.
pub const OP_OPTION: &str = "ostrel.op";
/// The extension holding a service's defaults for its rpcs.
pub const SERVICE_DEFAULTS_OPTION: &str = "ostrel.service_defaults";

/// The `(ostrel.op)` options of `method`; all fields unset when it sets none.
///
/// Options are read by their field numbers in Ostrel's own `ostrel/options.proto`, whatever the contract's
/// copy of that file calls them or declares under those numbers; a value that is not an `OpOptions` there is
/// a decode error.
pub fn read_op_options(method: &MethodDescriptor) -> Result<OpOptions, DecodeError> {
    decode(
        &method.options(),
        &OSTREL_OPTIONS.method_options,
        &OSTREL_OPTIONS.op,
    )
}

/// The `(ostrel.service_defaults)` options of `service`, read like [`read_op_options`].
pub fn read_service_defaults(service: &ServiceDescriptor) -> Result<OpOptions, DecodeError> {
    decode(
        &service.options(),
        &OSTREL_OPTIONS.service_options,
        &OSTREL_OPTIONS.service_defaults,
    )
}

/// The fields of `method`'s `(ostrel.op)` that Ostrel's `ostrel/options.proto` does not declare, each written as
/// the option path of the message holding it followed by its field number (`retry.9`, or `99` at the top), in the
/// order they appear; empty when it sets none.
pub fn unknown_op_option_fields(
    method: &MethodDescriptor,
) -> Result<Vec<String>, DecodeError> {
    unknown_fields(
        &method.options(),
        &OSTREL_OPTIONS.method_options,
        &OSTREL_OPTIONS.op,
    )
}

/// The unknown fields of `service`'s `(ostrel.service_defaults)`, listed like [`unknown_op_option_fields`].
pub fn unknown_service_default_fields(
    service: &ServiceDescriptor,
) -> Result<Vec<String>, DecodeError> {
    unknown_fields(
        &service.options(),
        &OSTREL_OPTIONS.service_options,
        &OSTREL_OPTIONS.service_defaults,
    )
}

/// The descriptors of `ostrel/options.proto` as Ostrel compiled it.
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

/// The `OpOptions` an options message holds under `extension`'s field number; all fields unset when it holds
/// none.
fn decode(
    options: &DynamicMessage,
    container: &MessageDescriptor,
    extension: &ExtensionDescriptor,
) -> Result<OpOptions, DecodeError> {
    reread(options, container)?
        .get_extension(extension)
        .as_message()
        .map(DynamicMessage::transcode_to)
        .transpose()
        .map(Option::unwrap_or_default)
}

/// `options` decoded against Ostrel's own descriptor of their options message, so the Ostrel extensions are read
/// by field number.
fn reread(
    options: &DynamicMessage,
    container: &MessageDescriptor,
) -> Result<DynamicMessage, DecodeError> {
    DynamicMessage::decode(container.clone(), options.encode_to_vec().as_slice())
}

fn unknown_fields(
    options: &DynamicMessage,
    container: &MessageDescriptor,
    extension: &ExtensionDescriptor,
) -> Result<Vec<String>, DecodeError> {
    let mut found = Vec::new();
    collect_unknown_fields(
        &reread(options, container)?.get_extension(extension),
        None,
        &mut found,
    );
    Ok(found)
}

/// Appends the unknown fields of `value`, a message or a list of messages, depth first.
fn collect_unknown_fields(value: &Value, path: Option<&str>, found: &mut Vec<String>) {
    let within = |name: &str| path.map_or_else(|| name.to_owned(), |path| format!("{path}.{name}"));
    let messages: Vec<&DynamicMessage> = match value {
        Value::Message(message) => vec![message],
        Value::List(items) => items.iter().filter_map(Value::as_message).collect(),
        Value::Bool(_)
        | Value::I32(_)
        | Value::I64(_)
        | Value::U32(_)
        | Value::U64(_)
        | Value::F32(_)
        | Value::F64(_)
        | Value::String(_)
        | Value::Bytes(_)
        | Value::EnumNumber(_)
        | Value::Map(_) => Vec::new(),
    };
    for message in messages {
        found.extend(
            message
                .unknown_fields()
                .map(|unknown| within(&unknown.number().to_string())),
        );
        for (field, nested) in message.fields() {
            collect_unknown_fields(nested, Some(&within(field.name())), found);
        }
    }
}

/// Whether the rpc or the service holding it is marked `deprecated`.
pub fn is_deprecated(method: &MethodDescriptor) -> bool {
    let deprecated = |options: DynamicMessage| {
        options
            .get_field_by_name("deprecated")
            .is_some_and(|value| value.as_bool() == Some(true))
    };
    deprecated(method.options()) || deprecated(method.parent_service().options())
}

#[cfg(test)]
#[path = "op_options_test.rs"]
mod op_options_test;
