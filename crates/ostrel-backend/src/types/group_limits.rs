use std::collections::BTreeMap;
use std::num::NonZeroU32;

use ostrel_gateway_proto::identifiers::{GroupName, GroupNameError};
use ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits as WireGroupLimits;

/// How many attempts of one op may run in one group at once, as the call's policy snapshot says: a limit for
/// every group, and a limit of its own for some. A group without a limit runs as many as its responders take.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupLimits {
    default_limit: Option<NonZeroU32>,
    per_group: BTreeMap<GroupName, NonZeroU32>,
}

/// Why a policy snapshot's group limits cannot be enforced.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GroupLimitsError {
    #[error("the default group limit is zero, which would let no attempt run")]
    ZeroDefault,
    #[error("the limit of group {group:?} is zero, which would let no attempt run")]
    Zero { group: String },
    #[error("{group:?} is not a group name: {error}")]
    NotAGroup {
        group: String,
        error: GroupNameError,
    },
}

impl GroupLimits {
    pub fn parse(wire: Option<&WireGroupLimits>) -> Result<Self, GroupLimitsError> {
        let Some(wire) = wire else {
            return Ok(Self::default());
        };
        let default_limit = wire
            .default_limit
            .map(|limit| NonZeroU32::new(limit).ok_or(GroupLimitsError::ZeroDefault))
            .transpose()?;
        let mut per_group = BTreeMap::new();
        for (name, limit) in &wire.per_group {
            let group = GroupName::try_from(name.as_str()).map_err(|error| {
                GroupLimitsError::NotAGroup {
                    group: name.clone(),
                    error,
                }
            })?;
            let limit = NonZeroU32::new(*limit).ok_or_else(|| GroupLimitsError::Zero {
                group: name.clone(),
            })?;
            per_group.insert(group, limit);
        }
        Ok(Self {
            default_limit,
            per_group,
        })
    }

    /// The limit of `group`, if it has one: its own, else the default.
    pub fn limit_of(&self, group: &GroupName) -> Option<NonZeroU32> {
        self.per_group.get(group).copied().or(self.default_limit)
    }

    pub fn default_limit(&self) -> Option<NonZeroU32> {
        self.default_limit
    }

    pub fn per_group(&self) -> impl Iterator<Item = (&GroupName, NonZeroU32)> {
        self.per_group.iter().map(|(group, limit)| (group, *limit))
    }

    pub fn is_unlimited(&self) -> bool {
        self.default_limit.is_none() && self.per_group.is_empty()
    }
}

#[cfg(test)]
#[path = "group_limits_test.rs"]
mod group_limits_test;
