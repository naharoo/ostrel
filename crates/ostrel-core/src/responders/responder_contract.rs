//! The contract a responder's `Register` carries, and its compatibility with the latest revision.

use ostrel_gateway_proto::canonical_descriptor_set::{
    CanonicalizeError, ContentHash, ContentHashError, canonicalize,
};
use ostrel_gateway_proto::identifiers::ContractPackage;
use ostrel_registry::breaking_changes::{ContractDescriptors, ReadContractError};
use ostrel_registry::op_policy::ClusterPolicy;
use prost_reflect::DescriptorPool;

/// The contract of a responder's registration, read from the canonical descriptor set its codegen embedded.
#[derive(Debug, Clone)]
pub struct ResponderContract {
    descriptors: ContractDescriptors,
}

/// Why a responder's descriptor set is not the contract it says it is.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ResponderContractError {
    #[error("the responder's descriptor set has no canonical form: {0}")]
    NotCanonical(CanonicalizeError),
    #[error("the responder's descriptor hash {declared:?} is not a content hash: {error}")]
    HashNotAContentHash {
        declared: String,
        #[source]
        error: ContentHashError,
    },
    /// Descriptor sets are cached by the hash the responder declares, so a set that hashes to another one is
    /// refused rather than cached under a hash it does not have.
    #[error("the responder's descriptor set hashes to {actual}, not to the {declared} it declares")]
    HashMismatch {
        declared: ContentHash,
        actual: ContentHash,
    },
    #[error("the responder's descriptor set builds no descriptor pool: {reason}")]
    Unpoolable { reason: String },
    #[error("the responder's contract does not read: {0}")]
    Unreadable(ReadContractError),
}

impl ResponderContract {
    /// Reads `descriptor_set` as the contract `package`, accepting it only when it is canonical and hashes to
    /// `declared_hash`.
    pub fn read(
        package: &ContractPackage,
        descriptor_set: &[u8],
        declared_hash: &str,
        policy: &ClusterPolicy,
    ) -> Result<Self, ResponderContractError> {
        let declared: ContentHash =
            declared_hash
                .parse()
                .map_err(|error| ResponderContractError::HashNotAContentHash {
                    declared: declared_hash.to_owned(),
                    error,
                })?;
        let canonical =
            canonicalize(descriptor_set).map_err(ResponderContractError::NotCanonical)?;
        if *canonical.content_hash() != declared {
            return Err(ResponderContractError::HashMismatch {
                declared,
                actual: canonical.content_hash().clone(),
            });
        }
        let pool = DescriptorPool::decode(canonical.as_bytes()).map_err(|error| {
            ResponderContractError::Unpoolable {
                reason: error.to_string(),
            }
        })?;
        let descriptors = ContractDescriptors::read(pool, package, policy)
            .map_err(ResponderContractError::Unreadable)?;
        Ok(Self { descriptors })
    }

    pub fn descriptors(&self) -> &ContractDescriptors {
        &self.descriptors
    }
}

#[cfg(test)]
#[path = "responder_contract_test.rs"]
mod responder_contract_test;
