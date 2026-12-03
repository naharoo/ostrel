use std::collections::btree_map::Entry;

use ostrel_config::{AuthzDefaults, CapsConfig, ClusterConfig, GroupOverride, OpPolicyDefaults};
use ostrel_proto::identifiers::{GroupName, GroupNameError, OpId};
use ostrel_proto::ostrel as proto;

use super::caps::{cap_violations, group_limit_violation};
use super::layer::PolicyLayer;
use super::{
    CapViolation, CapsExceeded, EffectiveOpPolicy, InvalidOptions, OpGlob, OpGlobError,
    OptionError, SourceLayer, Sourced, builtin_policy,
};

/// The cluster's part of every op's Op Policy: built-in defaults merged with `defaults.op_policy` and
/// `auth.authz`, the `groups.overrides` and the `caps`. Built once from the cluster config, then used to
/// resolve and check the policy of each op.
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterPolicy {
    defaults: EffectiveOpPolicy,
    group_overrides: Vec<GroupOverrideRule>,
    caps: CapsConfig,
}

#[derive(Debug, Clone, PartialEq)]
struct GroupOverrideRule {
    ops: Vec<OpGlob>,
    group: GroupName,
    limit: u32,
}

/// Why the cluster config cannot provide an Op Policy for its ops.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("the cluster Op Policy is invalid ({} problem(s))", .problems.len())]
pub struct ClusterPolicyError {
    /// Never empty: the defaults' problems, then each override's in file order, then exceeded caps.
    pub problems: Vec<ClusterPolicyProblem>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ClusterPolicyProblem {
    #[error("defaults.op_policy: {0}")]
    InvalidDefault(#[source] OptionError),
    #[error("groups.overrides[{index}].group: `{text}` is not a group name")]
    InvalidOverrideGroup {
        index: usize,
        text: String,
        #[source]
        source: GroupNameError,
    },
    #[error("groups.overrides[{index}].ops: `{text}` is not an op glob")]
    InvalidOverrideGlob {
        index: usize,
        text: String,
        #[source]
        source: OpGlobError,
    },
    #[error("groups.overrides[{index}].ops is empty, so the override applies to no op")]
    OverrideWithoutOps { index: usize },
    /// A built-in or cluster default, or a group override, that every op inheriting it would exceed.
    #[error("{0}")]
    DefaultExceedsCap(#[source] CapViolation),
}

impl ClusterPolicy {
    pub fn from_config(config: &ClusterConfig) -> Result<Self, ClusterPolicyError> {
        Self::new(
            &config.defaults.op_policy,
            &config.auth.authz,
            &config.groups.overrides,
            &config.caps,
        )
    }

    /// Fails with every problem found. Caps are checked only when the defaults and overrides are readable.
    pub fn new(
        defaults: &OpPolicyDefaults,
        authz: &AuthzDefaults,
        overrides: &[GroupOverride],
        caps: &CapsConfig,
    ) -> Result<Self, ClusterPolicyError> {
        let mut problems = Vec::new();
        let cluster_layer = PolicyLayer::from_cluster_defaults(defaults, authz)
            .map_err(|invalid| {
                problems.extend(
                    invalid
                        .problems
                        .into_iter()
                        .map(ClusterPolicyProblem::InvalidDefault),
                );
            })
            .ok();
        let group_overrides: Vec<GroupOverrideRule> = overrides
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| GroupOverrideRule::read(index, entry, &mut problems))
            .collect();
        let Some(cluster_layer) = cluster_layer.filter(|_| problems.is_empty()) else {
            return Err(ClusterPolicyError { problems });
        };

        let mut cluster_defaults = builtin_policy();
        cluster_defaults.overlay(cluster_layer);
        let exceeded = cap_violations(&cluster_defaults, caps)
            .into_iter()
            .chain(group_overrides.iter().filter_map(|rule| {
                group_limit_violation(
                    &rule.group,
                    &Sourced::new(rule.limit, SourceLayer::GroupOverride),
                    caps,
                )
            }))
            .map(ClusterPolicyProblem::DefaultExceedsCap);
        problems.extend(exceeded);
        if !problems.is_empty() {
            return Err(ClusterPolicyError { problems });
        }
        Ok(Self {
            defaults: cluster_defaults,
            group_overrides,
            caps: caps.clone(),
        })
    }

    pub fn caps(&self) -> &CapsConfig {
        &self.caps
    }

    /// The effective Op Policy of `op`: the cluster defaults, then the service's
    /// `(ostrel.service_defaults)`, then the rpc's `(ostrel.op)`, then the group overrides matching `op`.
    /// Caps are not applied; see [`ClusterPolicy::check_caps`].
    pub fn resolve(
        &self,
        op: &OpId,
        service_defaults: Option<&proto::OpOptions>,
        op_options: Option<&proto::OpOptions>,
    ) -> Result<EffectiveOpPolicy, InvalidOptions> {
        let service_layer = read_layer(service_defaults, SourceLayer::Service);
        let op_layer = read_layer(op_options, SourceLayer::Op);
        let (service_layer, op_layer) = match (service_layer, op_layer) {
            (Ok(service_layer), Ok(op_layer)) => (service_layer, op_layer),
            (service_layer, op_layer) => {
                let problems = [service_layer.err(), op_layer.err()]
                    .into_iter()
                    .flatten()
                    .flat_map(|invalid| invalid.problems)
                    .collect();
                return Err(InvalidOptions { problems });
            }
        };

        let mut policy = self.defaults.clone();
        policy.overlay(service_layer);
        policy.overlay(op_layer);
        self.apply_group_overrides(op, &mut policy);
        Ok(policy)
    }

    /// Rejects, never clamps, every value above its cap.
    pub fn check_caps(&self, policy: &EffectiveOpPolicy) -> Result<(), CapsExceeded> {
        let violations = cap_violations(policy, &self.caps);
        if violations.is_empty() {
            Ok(())
        } else {
            Err(CapsExceeded { violations })
        }
    }

    /// Overlapping overrides for one group resolve to the lowest limit, so their order in the file never
    /// loosens a limit.
    fn apply_group_overrides(&self, op: &OpId, policy: &mut EffectiveOpPolicy) {
        let matching = self
            .group_overrides
            .iter()
            .filter(|rule| rule.ops.iter().any(|glob| glob.matches(op)));
        for rule in matching {
            let limit = Sourced::new(rule.limit, SourceLayer::GroupOverride);
            match policy
                .group_max_in_flight
                .per_group
                .entry(rule.group.clone())
            {
                Entry::Vacant(vacant) => {
                    vacant.insert(limit);
                }
                Entry::Occupied(mut occupied) => {
                    if rule.limit < occupied.get().value {
                        occupied.insert(limit);
                    }
                }
            }
        }
    }
}

fn read_layer(
    options: Option<&proto::OpOptions>,
    source: SourceLayer,
) -> Result<PolicyLayer, InvalidOptions> {
    options.map_or_else(
        || Ok(PolicyLayer::empty(source)),
        |options| PolicyLayer::from_op_options(options, source),
    )
}

impl GroupOverrideRule {
    fn read(
        index: usize,
        entry: &GroupOverride,
        problems: &mut Vec<ClusterPolicyProblem>,
    ) -> Option<Self> {
        let problems_before = problems.len();
        if entry.ops.is_empty() {
            problems.push(ClusterPolicyProblem::OverrideWithoutOps { index });
        }
        let group = entry
            .group
            .parse::<GroupName>()
            .map_err(|source| {
                problems.push(ClusterPolicyProblem::InvalidOverrideGroup {
                    index,
                    text: entry.group.clone(),
                    source,
                });
            })
            .ok();
        let mut ops = Vec::with_capacity(entry.ops.len());
        for text in &entry.ops {
            match text.parse::<OpGlob>() {
                Ok(glob) => ops.push(glob),
                Err(source) => problems.push(ClusterPolicyProblem::InvalidOverrideGlob {
                    index,
                    text: text.clone(),
                    source,
                }),
            }
        }
        let group = group.filter(|_| problems.len() == problems_before)?;
        Some(Self {
            ops,
            group,
            limit: entry.group_max_in_flight,
        })
    }
}

#[cfg(test)]
#[path = "cluster_policy_test.rs"]
mod cluster_policy_test;
