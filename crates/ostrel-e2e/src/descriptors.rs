//! A contract's descriptor set changed by a scenario, with the content hash a registration of it must carry.
//!
//! The set is edited as a reflected message, so the `ostrel.op` options of every rpc survive an edit: a set
//! decoded into `prost_types` drops the extensions it does not know.

use std::sync::LazyLock;

use ostrel_gateway_proto::canonical_descriptor_set::{CanonicalizeError, canonicalize};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{FILE_DESCRIPTOR_SET, OpOptions};
use prost::Message as _;
use prost_reflect::prost::DecodeError;
use prost_reflect::{
    DescriptorPool, DynamicMessage, ExtensionDescriptor, MessageDescriptor, Value,
};

/// A canonical descriptor set and its content hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    pub descriptor_set: Vec<u8>,
    pub content_hash: String,
}

/// Why a contract could not be read or changed.
#[derive(Debug, thiserror::Error)]
pub enum ContractError {
    #[error(transparent)]
    Canonical(#[from] CanonicalizeError),
    #[error("the options of `{op}` do not decode: {source}")]
    Options {
        op: String,
        #[source]
        source: DecodeError,
    },
    #[error("the contract has no service `{0}`")]
    NoService(String),
    #[error("the contract has no rpc `{service}/{method}`")]
    NoRpc { service: String, method: String },
}

impl Contract {
    /// The canonical form of `descriptor_set`, which is the form a registration carries.
    pub fn of(descriptor_set: &[u8]) -> Result<Self, ContractError> {
        let canonical = canonicalize(descriptor_set)?;
        Ok(Self {
            content_hash: canonical.content_hash().as_str().to_owned(),
            descriptor_set: canonical.into_bytes(),
        })
    }

    /// The contract with one more rpc in `service`, a copy of the first rpc the service has with its options:
    /// a change that only adds.
    pub fn with_rpc(self, service: &str, method: &str) -> Result<Self, ContractError> {
        self.changed(|set| {
            let declared = service_of(set, service)?;
            let rpcs = list_mut(declared, "method")
                .ok_or_else(|| ContractError::NoService(service.to_owned()))?;
            let mut added = rpcs
                .first()
                .cloned()
                .ok_or_else(|| ContractError::NoService(service.to_owned()))?;
            added
                .as_message_mut()
                .ok_or_else(|| ContractError::NoService(service.to_owned()))?
                .set_field_by_name("name", Value::String(method.to_owned()));
            rpcs.push(added);
            Ok(())
        })
    }

    /// The contract with one more rpc in `service` of the exchange pattern `pattern`, which takes and answers the
    /// types of the first rpc the service has and sets no option: its op has the policy the cluster gives an op
    /// that sets none.
    pub fn with_rpc_of_pattern(
        self,
        service: &str,
        method: &str,
        pattern: ExchangePattern,
    ) -> Result<Self, ContractError> {
        let (client_streaming, server_streaming) = match pattern {
            ExchangePattern::Unspecified | ExchangePattern::RequestResponse => (false, false),
            ExchangePattern::RequestStream => (false, true),
            ExchangePattern::StreamRequest => (true, false),
            ExchangePattern::Channel => (true, true),
        };
        self.changed(|set| {
            let declared = service_of(set, service)?;
            let rpcs = list_mut(declared, "method")
                .ok_or_else(|| ContractError::NoService(service.to_owned()))?;
            let mut added = rpcs
                .first()
                .cloned()
                .ok_or_else(|| ContractError::NoService(service.to_owned()))?;
            let rpc = added
                .as_message_mut()
                .ok_or_else(|| ContractError::NoService(service.to_owned()))?;
            rpc.set_field_by_name("name", Value::String(method.to_owned()));
            rpc.clear_field_by_name("options");
            rpc.set_field_by_name("client_streaming", Value::Bool(client_streaming));
            rpc.set_field_by_name("server_streaming", Value::Bool(server_streaming));
            rpcs.push(added);
            Ok(())
        })
    }

    /// The contract whose rpc `service/method` takes `request_type`, a fully qualified type name with its
    /// leading dot: a change no revision may make.
    pub fn with_request_type(
        self,
        service: &str,
        method: &str,
        request_type: &str,
    ) -> Result<Self, ContractError> {
        self.changed(|set| {
            rpc_of(set, service, method)?
                .set_field_by_name("input_type", Value::String(request_type.to_owned()));
            Ok(())
        })
    }

    /// The `ostrel.op` options of the rpc `service/method`; all fields unset when it sets none.
    pub fn op_options(&self, service: &str, method: &str) -> Result<OpOptions, ContractError> {
        let mut set = self.reflected()?;
        op_options_of(rpc_of(&mut set, service, method)?, service, method)
    }

    /// The contract whose rpc `service/method` carries the options `change` makes of its own, every other
    /// rpc keeping its options.
    pub fn with_op_options(
        self,
        service: &str,
        method: &str,
        change: impl FnOnce(&mut OpOptions),
    ) -> Result<Self, ContractError> {
        self.changed(|set| {
            let rpc = rpc_of(set, service, method)?;
            let mut options = op_options_of(rpc, service, method)?;
            change(&mut options);
            let mut written = DynamicMessage::new(reflection().op_options.clone());
            written
                .transcode_from(&options)
                .map_err(|source| options_error(service, method, source))?;
            rpc.get_field_by_name_mut("options")
                .and_then(Value::as_message_mut)
                .ok_or_else(|| ContractError::NoRpc {
                    service: service.to_owned(),
                    method: method.to_owned(),
                })?
                .set_extension(&reflection().op, Value::Message(written));
            Ok(())
        })
    }

    /// The `ostrel.service_defaults` options of `service`; all fields unset when it sets none.
    pub fn service_defaults(&self, service: &str) -> Result<OpOptions, ContractError> {
        let mut set = self.reflected()?;
        service_defaults_of(service_of(&mut set, service)?, service)
    }

    /// The contract whose `service` carries the default options `change` makes of its own, every rpc keeping
    /// its own.
    pub fn with_service_defaults(
        self,
        service: &str,
        change: impl FnOnce(&mut OpOptions),
    ) -> Result<Self, ContractError> {
        self.changed(|set| {
            let declared = service_of(set, service)?;
            let mut options = service_defaults_of(declared, service)?;
            change(&mut options);
            let mut written = DynamicMessage::new(reflection().op_options.clone());
            written
                .transcode_from(&options)
                .map_err(|source| options_error(service, "", source))?;
            declared
                .get_field_by_name_mut("options")
                .and_then(Value::as_message_mut)
                .ok_or_else(|| ContractError::NoService(service.to_owned()))?
                .set_extension(&reflection().service_defaults, Value::Message(written));
            Ok(())
        })
    }

    fn reflected(&self) -> Result<DynamicMessage, ContractError> {
        DynamicMessage::decode(
            reflection().file_descriptor_set.clone(),
            self.descriptor_set.as_slice(),
        )
        .map_err(|source| ContractError::Canonical(CanonicalizeError::Decode(source)))
    }

    fn changed(
        self,
        change: impl FnOnce(&mut DynamicMessage) -> Result<(), ContractError>,
    ) -> Result<Self, ContractError> {
        let mut set = self.reflected()?;
        change(&mut set)?;
        Self::of(&set.encode_to_vec())
    }
}

fn options_error(service: &str, method: &str, source: DecodeError) -> ContractError {
    ContractError::Options {
        op: format!("{service}/{method}"),
        source,
    }
}

fn op_options_of(
    rpc: &mut DynamicMessage,
    service: &str,
    method: &str,
) -> Result<OpOptions, ContractError> {
    rpc.get_field_by_name_mut("options")
        .and_then(Value::as_message_mut)
        .and_then(|options| {
            options
                .get_extension(&reflection().op)
                .as_message()
                .cloned()
        })
        .map(|declared| declared.transcode_to())
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|source| options_error(service, method, source))
}

fn service_defaults_of(
    service: &mut DynamicMessage,
    name: &str,
) -> Result<OpOptions, ContractError> {
    service
        .get_field_by_name_mut("options")
        .and_then(Value::as_message_mut)
        .and_then(|options| {
            options
                .get_extension(&reflection().service_defaults)
                .as_message()
                .cloned()
        })
        .map(|declared| declared.transcode_to())
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|source| options_error(name, "", source))
}

/// The descriptors of `google.protobuf.FileDescriptorSet` and of `ostrel/options.proto` as Ostrel compiled them.
struct Reflection {
    file_descriptor_set: MessageDescriptor,
    op_options: MessageDescriptor,
    op: ExtensionDescriptor,
    service_defaults: ExtensionDescriptor,
}

static REFLECTION: LazyLock<Reflection> = LazyLock::new(reflection_of_ostrel_options);

fn reflection() -> &'static Reflection {
    &REFLECTION
}

#[expect(
    clippy::expect_used,
    reason = "the descriptor set is generated at build time from ostrel/options.proto and its imports"
)]
fn reflection_of_ostrel_options() -> Reflection {
    let pool = DescriptorPool::decode(FILE_DESCRIPTOR_SET)
        .expect("the descriptor set Ostrel was compiled from decodes");
    Reflection {
        file_descriptor_set: pool
            .get_message_by_name("google.protobuf.FileDescriptorSet")
            .expect("Ostrel's descriptor set includes descriptor.proto"),
        op_options: pool
            .get_message_by_name("ostrel.OpOptions")
            .expect("Ostrel's descriptor set includes ostrel/options.proto"),
        op: pool
            .get_extension_by_name("ostrel.op")
            .expect("Ostrel's descriptor set includes ostrel/options.proto"),
        service_defaults: pool
            .get_extension_by_name("ostrel.service_defaults")
            .expect("Ostrel's descriptor set includes ostrel/options.proto"),
    }
}

/// The repeated field `field` of `message`.
fn list_mut<'a>(message: &'a mut DynamicMessage, field: &str) -> Option<&'a mut Vec<Value>> {
    message
        .get_field_by_name_mut(field)
        .and_then(Value::as_list_mut)
}

/// The items of the repeated field `field` of `message`; none when the message has no such field.
fn items_mut<'a>(message: &'a mut DynamicMessage, field: &str) -> &'a mut [Value] {
    list_mut(message, field).map_or(&mut [], Vec::as_mut_slice)
}

fn named<'a>(items: &'a mut [Value], name: &str) -> Option<&'a mut DynamicMessage> {
    items
        .iter_mut()
        .filter_map(Value::as_message_mut)
        .find(|item| {
            item.get_field_by_name("name")
                .is_some_and(|declared| declared.as_str() == Some(name))
        })
}

fn service_of<'a>(
    set: &'a mut DynamicMessage,
    service: &str,
) -> Result<&'a mut DynamicMessage, ContractError> {
    items_mut(set, "file")
        .iter_mut()
        .filter_map(Value::as_message_mut)
        .find_map(|file| named(items_mut(file, "service"), service))
        .ok_or_else(|| ContractError::NoService(service.to_owned()))
}

fn rpc_of<'a>(
    set: &'a mut DynamicMessage,
    service: &str,
    method: &str,
) -> Result<&'a mut DynamicMessage, ContractError> {
    let declared = service_of(set, service)?;
    named(items_mut(declared, "method"), method).ok_or_else(|| ContractError::NoRpc {
        service: service.to_owned(),
        method: method.to_owned(),
    })
}

#[cfg(test)]
#[path = "descriptors_test.rs"]
mod descriptors_test;
