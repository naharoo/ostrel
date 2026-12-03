//! The effective Op Policy of an op: built-in defaults, the cluster's `defaults.op_policy` and `auth.authz`, the
//! contract's `(ostrel.service_defaults)` and `(ostrel.op)` options and the cluster's group overrides, merged
//! layer by layer with the source layer of every field recorded, then checked against the cluster's caps.

mod builtin;
mod caps;
mod cluster_policy;
mod duration_text;
mod effective;
mod layer;
mod op_glob;
mod policy_field;
mod proto_enums;
mod source_layer;

pub use builtin::builtin_policy;
pub use caps::{Cap, CapViolation, CapsExceeded, LimitValue};
pub use cluster_policy::{ClusterPolicy, ClusterPolicyError, ClusterPolicyProblem};
pub use effective::{
    EffectiveAuthz, EffectiveBackoff, EffectiveCollect, EffectiveGroupSelection,
    EffectiveIdempotency, EffectiveOpPolicy, EffectiveRetry, EffectiveStream, GroupLimits,
    IdempotencyKeySource,
};
pub use layer::{InvalidOptions, OptionError, OptionErrorKind};
pub use op_glob::{OpGlob, OpGlobError};
pub use policy_field::PolicyField;
pub use source_layer::{SourceLayer, Sourced};
