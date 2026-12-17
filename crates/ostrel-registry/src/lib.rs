//! Contract registry logic: contracts in the Backend, descriptor pools, option parsing, operation policy layering and caps, and semantic and breaking-change rules.

pub mod breaking_changes;
pub mod contract_descriptor;
pub mod contract_ops;
mod contract_rules;
pub mod latest_revisions;
pub mod op_policy;
pub mod pipeline;
pub mod render;
pub mod schema_validation;
pub mod semantic_rules;
pub mod servability;
pub mod structural_diff;
#[cfg(test)]
mod test_backend;

pub use contract_rules::ContractRules;
