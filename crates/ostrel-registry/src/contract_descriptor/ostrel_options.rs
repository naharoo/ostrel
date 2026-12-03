use std::sync::LazyLock;

use ostrel_proto::ostrel::{FILE_DESCRIPTOR_SET, OpOptions};
use prost_reflect::prost::{DecodeError, Message as _};
use prost_reflect::{
    DescriptorPool, DynamicMessage, ExtensionDescriptor, MessageDescriptor, MethodDescriptor,
    ServiceDescriptor,
};

/// The extension holding an rpc's options.
pub(crate) const OP_OPTION: &str = "ostrel.op";
/// The extension holding a service's defaults for its rpcs.
pub(crate) const SERVICE_DEFAULTS_OPTION: &str = "ostrel.service_defaults";

/// The `(ostrel.op)` options of `method`; all fields unset when it sets none.
///
/// Options are read by their field numbers in Ostrel's own `ostrel/options.proto`, whatever the contract's
/// copy of that file calls them or declares under those numbers; a value that is not an `OpOptions` there is
/// a decode error.
pub(crate) fn read_op_options(method: &MethodDescriptor) -> Result<OpOptions, DecodeError> {
    decode(
        &method.options(),
        &OSTREL_OPTIONS.method_options,
        &OSTREL_OPTIONS.op,
    )
}

/// The `(ostrel.service_defaults)` options of `service`, read like [`read_op_options`].
pub(crate) fn read_service_defaults(service: &ServiceDescriptor) -> Result<OpOptions, DecodeError> {
    decode(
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
    let reread = DynamicMessage::decode(container.clone(), options.encode_to_vec().as_slice())?;
    reread
        .get_extension(extension)
        .as_message()
        .map(DynamicMessage::transcode_to)
        .transpose()
        .map(Option::unwrap_or_default)
}

#[cfg(test)]
#[path = "ostrel_options_test.rs"]
mod ostrel_options_test;
