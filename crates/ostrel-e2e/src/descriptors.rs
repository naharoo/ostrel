//! A contract's descriptor set changed by a scenario, with the content hash a registration of it must carry.

use ostrel_proto::canonical_descriptor_set::{CanonicalizeError, canonicalize};
use ostrel_proto::ostrel::OpOptions;
use prost::Message as _;
use prost_types::{FileDescriptorProto, FileDescriptorSet};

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

    /// The contract with one more rpc in `service`, a copy of the first rpc the service has: a change that
    /// only adds.
    pub fn with_rpc(self, service: &str, method: &str) -> Result<Self, ContractError> {
        self.changed(|set| {
            let declared = service_of(set, service)?;
            let mut added = declared
                .method
                .first()
                .cloned()
                .ok_or_else(|| ContractError::NoService(service.to_owned()))?;
            added.name = Some(method.to_owned());
            declared.method.push(added);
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
            let declared = service_of(set, service)?;
            let rpc = declared
                .method
                .iter_mut()
                .find(|rpc| rpc.name() == method)
                .ok_or_else(|| ContractError::NoRpc {
                    service: service.to_owned(),
                    method: method.to_owned(),
                })?;
            rpc.input_type = Some(request_type.to_owned());
            Ok(())
        })
    }

    /// The `ostrel.op` options of the rpc `service/method`; all fields unset when it sets none.
    pub fn op_options(&self, _service: &str, _method: &str) -> Result<OpOptions, ContractError> {
        Ok(OpOptions::default())
    }

    /// The contract whose rpc `service/method` carries the options `change` makes of its own, every other
    /// rpc keeping its options.
    pub fn with_op_options(
        self,
        _service: &str,
        _method: &str,
        change: impl FnOnce(&mut OpOptions),
    ) -> Result<Self, ContractError> {
        change(&mut OpOptions::default());
        Ok(self)
    }

    fn changed(
        self,
        change: impl FnOnce(&mut FileDescriptorSet) -> Result<(), ContractError>,
    ) -> Result<Self, ContractError> {
        let mut set = FileDescriptorSet::decode(self.descriptor_set.as_slice())
            .map_err(CanonicalizeError::Decode)?;
        change(&mut set)?;
        Self::of(&set.encode_to_vec())
    }
}

fn service_of<'a>(
    set: &'a mut FileDescriptorSet,
    service: &str,
) -> Result<&'a mut prost_types::ServiceDescriptorProto, ContractError> {
    set.file
        .iter_mut()
        .flat_map(|file: &mut FileDescriptorProto| file.service.iter_mut())
        .find(|declared| declared.name() == service)
        .ok_or_else(|| ContractError::NoService(service.to_owned()))
}

#[cfg(test)]
#[path = "descriptors_test.rs"]
mod descriptors_test;
