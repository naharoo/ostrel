use ostrel_gateway_proto::canonical_descriptor_set::{
    CanonicalDescriptorSet, CanonicalizeError, canonicalize,
};
use prost_reflect::DescriptorPool;

/// A pushed descriptor set in canonical form, linked into its own descriptor pool.
#[derive(Debug, Clone)]
pub struct LinkedContract {
    canonical: CanonicalDescriptorSet,
    pool: DescriptorPool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    #[error("the descriptor set is not valid: {0}")]
    Canonical(CanonicalizeError),
    /// An import is missing or a reference does not resolve.
    #[error("the descriptor set does not link: {reason}")]
    Unlinkable { reason: String },
    #[error("no file of the descriptor set has package {package}")]
    PackageNotInSet { package: String },
}

impl LinkedContract {
    pub fn canonical(&self) -> &CanonicalDescriptorSet {
        &self.canonical
    }

    pub fn pool(&self) -> &DescriptorPool {
        &self.pool
    }
}

/// Canonicalises `descriptor_set`: the step that reads the upload and nothing else.
pub(crate) fn parse(descriptor_set: &[u8]) -> Result<CanonicalDescriptorSet, LinkError> {
    canonicalize(descriptor_set).map_err(LinkError::Canonical)
}

/// Builds a descriptor pool of `canonical`, which must hold a file of `package`.
pub(crate) fn link_canonical(
    canonical: CanonicalDescriptorSet,
    package: &str,
) -> Result<LinkedContract, LinkError> {
    let pool =
        DescriptorPool::decode(canonical.as_bytes()).map_err(|error| LinkError::Unlinkable {
            reason: error.to_string(),
        })?;
    if !pool.files().any(|file| file.package_name() == package) {
        return Err(LinkError::PackageNotInSet {
            package: package.to_owned(),
        });
    }
    Ok(LinkedContract { canonical, pool })
}

#[cfg(test)]
pub(crate) fn link(descriptor_set: &[u8], package: &str) -> Result<LinkedContract, LinkError> {
    link_canonical(parse(descriptor_set)?, package)
}

#[cfg(test)]
#[path = "linked_test.rs"]
mod linked_test;
