//! Authorization decisions: an op's `authz.call`, `authz.serve` and `authz.cancel` rules, the `auth.authz` defaults
//! that stand in for absent rules, and the fixed attach rule.
//!
//! Every decision fails closed: a rule that cannot be evaluated denies. Which rule applies to an op is decided by the
//! op's effective Op Policy; this module compiles the chosen rule and evaluates it.

mod attach;
mod call_rule_cache;
mod decision;
mod defaults;
mod rule;
#[cfg(test)]
mod test_support;

pub use attach::authorize_attach;
pub use call_rule_cache::{
    CALL_RULE_CACHE_CAPACITY, CallRuleCache, GroupTargetCache, ProgramCache,
};
pub use decision::{AuthzDecision, Denial};
pub use defaults::{AuthzDefaultRules, AuthzDefaultsError};
pub use rule::{CallRule, CancelRule, ServeRule};
