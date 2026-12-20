use std::collections::btree_map::Entry;

use ostrel_config::{AuthzDefaults, CapsConfig, ClusterConfig, GroupOverride, OpPolicyDefaults};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_gateway_proto::ostrel as proto;

use super::caps::{cap_violations, group_limit_violation};
use super::layer::PolicyLayer;
use super::non_empty::NonEmpty;
use super::{
    CapViolation, CapsExceeded, EffectiveOpPolicy, InvalidOptions, SourceLayer, Sourced,
    builtin_policy,
};

/// The cluster's part of every op's Op Policy: built-in defaults merged with `defaults.op_policy` and
/// `auth.authz`, the `groups.overrides` and the `caps`. Built once from the cluster config, then used to
/// resolve and check the policy of each op.
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterPolicy {
    defaults: EffectiveOpPolicy,
    group_overrides: Vec<GroupOverride>,
    caps: CapsConfig,
}

/// The cluster defaults or group overrides cannot serve any op.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid cluster Op Policy: {problems}")]
pub struct ClusterPolicyError {
    problems: NonEmpty<ClusterPolicyProblem>,
}

impl ClusterPolicyError {
    /// Never empty: the defaults' cap violations in [`super::Cap::ALL`] order, then each override's problems
    /// in file order.
    pub fn problems(&self) -> &[ClusterPolicyProblem] {
        self.problems.as_slice()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClusterPolicyProblem {
    /// A default or override value above its cap, which every op inheriting it would exceed.
    #[error("{0}")]
    CapExceeded(CapViolation),
    /// An override whose `ops` list is empty. Structural validation rejects it too, but a config that skipped
    /// validation must not get an override that silently applies to no op.
    #[error(
        "groups.overrides[{index}].ops is empty, so the override of group {group} applies to no op"
    )]
    OverrideWithoutOps { index: usize, group: GroupName },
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

    pub fn new(
        defaults: &OpPolicyDefaults,
        authz: &AuthzDefaults,
        overrides: &[GroupOverride],
        caps: &CapsConfig,
    ) -> Result<Self, ClusterPolicyError> {
        let mut cluster_defaults = builtin_policy();
        cluster_defaults.overlay(PolicyLayer::from_cluster_defaults(defaults, authz));
        let problems: Vec<ClusterPolicyProblem> = cap_violations(&cluster_defaults, caps)
            .into_iter()
            .map(ClusterPolicyProblem::CapExceeded)
            .chain(
                overrides
                    .iter()
                    .enumerate()
                    .flat_map(|(index, group_override)| {
                        override_problems(index, group_override, caps)
                    }),
            )
            .collect();
        if let Some(problems) = NonEmpty::new(problems) {
            return Err(ClusterPolicyError { problems });
        }
        Ok(Self {
            defaults: cluster_defaults,
            group_overrides: overrides.to_vec(),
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
            (Err(invalid), Ok(_)) | (Ok(_), Err(invalid)) => return Err(invalid),
            (Err(service_invalid), Err(op_invalid)) => {
                return Err(service_invalid.followed_by(op_invalid));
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
        NonEmpty::new(cap_violations(policy, &self.caps))
            .map_or(Ok(()), |violations| Err(CapsExceeded::new(violations)))
    }

    /// Overlapping overrides for one group resolve to the lowest limit, so their order in the file never
    /// loosens a limit.
    fn apply_group_overrides(&self, op: &OpId, policy: &mut EffectiveOpPolicy) {
        let op = op.to_string();
        let matching = self
            .group_overrides
            .iter()
            .filter(|rule| rule.ops.iter().any(|glob| glob.matches(&op)));
        for rule in matching {
            let limit = Sourced::new(rule.group_max_in_flight, SourceLayer::GroupOverride);
            match policy
                .group_max_in_flight
                .per_group
                .entry(rule.group.clone())
            {
                Entry::Vacant(vacant) => {
                    vacant.insert(limit);
                }
                Entry::Occupied(mut occupied) => {
                    if rule.group_max_in_flight < occupied.get().value {
                        occupied.insert(limit);
                    }
                }
            }
        }
    }
}

fn override_problems(
    index: usize,
    group_override: &GroupOverride,
    caps: &CapsConfig,
) -> impl Iterator<Item = ClusterPolicyProblem> {
    let without_ops =
        group_override
            .ops
            .is_empty()
            .then(|| ClusterPolicyProblem::OverrideWithoutOps {
                index,
                group: group_override.group.clone(),
            });
    let cap_exceeded = group_limit_violation(
        &group_override.group,
        &Sourced::new(
            group_override.group_max_in_flight,
            SourceLayer::GroupOverride,
        ),
        caps,
    )
    .map(ClusterPolicyProblem::CapExceeded);
    without_ops.into_iter().chain(cap_exceeded)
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

#[cfg(test)]
#[path = "cluster_policy_test.rs"]
mod cluster_policy_test;
