//! Contracts and comparisons shared by the breaking-change unit tests.

use std::collections::BTreeSet;

use ostrel_config::{AuthzDefaults, CapsConfig, OpPolicyDefaults};

use super::{BreakingChange, ContractDescriptors, check_breaking_changes};
use crate::contract_descriptor::ElementPath;
use crate::contract_descriptor::test_support::{orders_pool, package};
use crate::op_policy::ClusterPolicy;

pub(crate) fn path(text: &str) -> ElementPath {
    ElementPath::literal(text)
}

pub(crate) fn cluster_policy() -> ClusterPolicy {
    cluster_policy_with(&OpPolicyDefaults::default())
}

pub(crate) fn cluster_policy_with(defaults: &OpPolicyDefaults) -> ClusterPolicy {
    ClusterPolicy::new(
        defaults,
        &AuthzDefaults::default(),
        &[],
        &CapsConfig::default(),
    )
    .expect("test cluster policy is valid")
}

/// The `acme.orders.v1` contract of `body`, read with the default cluster policy.
pub(crate) fn contract(body: &str) -> ContractDescriptors {
    ContractDescriptors::read(orders_pool(body), &package(), &cluster_policy())
        .expect("test contract reads")
}

/// The breaking changes from `old` to `new`, with no op in use; empty when the change is compatible.
pub(crate) fn changes(old: &str, new: &str) -> Vec<BreakingChange> {
    match check_breaking_changes(&contract(old), &contract(new), &BTreeSet::new()) {
        Ok(_) => Vec::new(),
        Err(breaking) => breaking.as_slice().to_vec(),
    }
}
