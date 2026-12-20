//! Group selection: which group of an op's membership a unicast call goes to.

use std::num::NonZeroUsize;
use std::time::Duration;

use ostrel_backend::types::{GroupInfo, GroupLimits, InstancePreference};
use ostrel_gateway_proto::identifiers::{GroupName, GroupNameError};
use ostrel_gateway_proto::ostrel::group_selection::Mode;
use ostrel_proto::ostrel::internal::v1::policy_snapshot;

/// How the group of a unicast call is chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupSelection {
    Any,
    /// The groups the call may go to, in the order they are preferred. A group outside the order is never
    /// selected, so an empty order selects nothing; `PREFERRED_NEEDS_GROUPS` keeps a valid op's order non-empty.
    Preferred(Vec<GroupName>),
    /// The group the call was pinned to at its admission.
    Targeted(GroupName),
}

/// How much more a group the asking node holds credits of counts in the draw of an `ANY` selection: the number
/// of extra shares each such candidate gets beside its own one. Zero draws every candidate alike, as the
/// selection did before locality existed. It orders nothing and filters nothing: it only weighs the groups the
/// eligibility rules already admit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalityWeight(u32);

impl LocalityWeight {
    pub const OFF: Self = Self(0);

    #[must_use]
    pub const fn new(extra_shares: u32) -> Self {
        Self(extra_shares)
    }
}

/// Which of a call's candidate groups `ANY` selection takes: a draw answering a number below the bound it is
/// given. A number at or above the bound wraps, so no draw selects outside the candidates.
pub struct GroupDraw<'a> {
    pub below: &'a (dyn Fn(NonZeroUsize) -> usize + Sync),
}

impl GroupDraw<'static> {
    /// Every candidate group with the same probability.
    pub const UNIFORM: Self = Self { below: &uniform };
}

fn uniform(bound: NonZeroUsize) -> usize {
    rand::random_range(0..bound.get())
}

/// Why the group selection of a policy snapshot is not one the core can apply.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GroupSelectionError {
    #[error("{value} is not a known group selection mode")]
    UnknownMode { value: i32 },
    #[error("the preferred group {name:?} is not a group name: {error}")]
    PreferredNotAGroup { name: String, error: GroupNameError },
    #[error("a TARGETED call's record names no group it is pinned to")]
    TargetGroupUnknown,
}

/// The instance preference a policy snapshot's group selection makes, none when it names no labels.
pub(crate) fn preference_of(
    selection: &policy_snapshot::GroupSelection,
) -> Option<InstancePreference> {
    let wait = Duration::from_millis(selection.prefer_instance_wait_ms);
    (!selection.prefer_instance_labels.is_empty() && !wait.is_zero()).then(|| InstancePreference {
        labels: selection
            .prefer_instance_labels
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect(),
        wait,
    })
}

impl GroupSelection {
    /// The group a TARGETED call is pinned to, which its record keeps.
    pub fn pinned_group(&self) -> Option<&GroupName> {
        match self {
            Self::Targeted(group) => Some(group),
            Self::Any | Self::Preferred(_) => None,
        }
    }

    /// The groups an invocation of the call can be claimed from: the group a TARGETED call is pinned to, the
    /// groups a PREFERRED call lists, and every group (`None`) for any other.
    pub fn claimable_from(&self) -> Option<&[GroupName]> {
        match self {
            Self::Targeted(group) => Some(std::slice::from_ref(group)),
            Self::Preferred(groups) => Some(groups),
            Self::Any => None,
        }
    }

    /// The selection a call's record describes: its policy snapshot's mode, with the group the record pinned a
    /// TARGETED call to, since the snapshot keeps the op's target expression rather than the group it resolved
    /// to.
    pub(crate) fn of_record(
        snapshot: &policy_snapshot::GroupSelection,
        pinned_group: Option<GroupName>,
    ) -> Result<Self, GroupSelectionError> {
        match Mode::try_from(snapshot.mode) {
            Ok(Mode::Any) => Ok(Self::Any),
            Ok(Mode::Preferred) => snapshot
                .preferred
                .iter()
                .map(|name| {
                    GroupName::try_from(name.as_str()).map_err(|error| {
                        GroupSelectionError::PreferredNotAGroup {
                            name: name.clone(),
                            error,
                        }
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Self::Preferred),
            Ok(Mode::Targeted) => pinned_group
                .map(Self::Targeted)
                .ok_or(GroupSelectionError::TargetGroupUnknown),
            Ok(Mode::Unspecified) | Err(_) => Err(GroupSelectionError::UnknownMode {
                value: snapshot.mode,
            }),
        }
    }

    /// The groups the selection admits, in the order it prefers them: those with a live registration, advertised
    /// credits and room under the call's `group_max_in_flight`; when none has both, those with a live
    /// registration and advertised credits, whose invocation waits in the queue until a slot frees; and when
    /// none advertises credit, every group with a live registration. The running count is approximate, so a
    /// group it reports full may have room by now: the claim stays the exact check.
    pub fn candidates<'m>(
        &self,
        members: &'m [GroupInfo],
        limits: &GroupLimits,
    ) -> Vec<&'m GroupInfo> {
        let live: Vec<&GroupInfo> = match self {
            Self::Any => members.iter().filter(|info| is_live(info)).collect(),
            Self::Preferred(order) => order
                .iter()
                .filter_map(|group| find(members, group))
                .filter(|info| is_live(info))
                .collect(),
            Self::Targeted(group) => find(members, group)
                .filter(|info| is_live(info))
                .into_iter()
                .collect(),
        };
        let with_credit: Vec<&GroupInfo> = live
            .iter()
            .copied()
            .filter(|info| info.advertised_credits > 0)
            .collect();
        let usable: Vec<&GroupInfo> = with_credit
            .iter()
            .copied()
            .filter(|info| has_room(info, limits))
            .collect();
        [usable, with_credit, live]
            .into_iter()
            .find(|tier| !tier.is_empty())
            .unwrap_or_default()
    }

    /// The group the call goes to: for `ANY` the candidate the draw names, otherwise the first candidate.
    pub fn select<'m>(
        &self,
        members: &'m [GroupInfo],
        limits: &GroupLimits,
        draw: &GroupDraw<'_>,
    ) -> Option<&'m GroupInfo> {
        self.select_weighted(members, limits, draw, LocalityWeight::OFF)
    }

    /// `select`, where an `ANY` call's draw also has `weight` extra shares for each candidate the asking node
    /// holds credits of, after one share for each candidate: share `i` below the number of candidates is
    /// candidate `i`, and the shares after them go round the candidates with local credits. A weight of zero asks
    /// the draw what `select` asks it and takes what it takes. `PREFERRED` and `TARGETED` take no weight.
    pub fn select_weighted<'m>(
        &self,
        members: &'m [GroupInfo],
        limits: &GroupLimits,
        draw: &GroupDraw<'_>,
        weight: LocalityWeight,
    ) -> Option<&'m GroupInfo> {
        let candidates = self.candidates(members, limits);
        if !matches!(self, Self::Any) {
            return candidates.first().copied();
        }
        let locals: Vec<&&GroupInfo> = candidates
            .iter()
            .filter(|info| info.local_credits > 0)
            .collect();
        let extra = usize::try_from(weight.0)
            .unwrap_or(usize::MAX)
            .saturating_mul(locals.len());
        let bound = NonZeroUsize::new(candidates.len().saturating_add(extra))?;
        let share = (draw.below)(bound) % bound;
        match share.checked_sub(candidates.len()) {
            None => candidates.get(share).copied(),
            Some(extra_share) => locals.get(extra_share % locals.len()).map(|info| **info),
        }
    }
}

fn has_room(info: &GroupInfo, limits: &GroupLimits) -> bool {
    limits
        .limit_of(&info.group)
        .is_none_or(|limit| info.running_attempts < u64::from(limit.get()))
}

fn is_live(info: &GroupInfo) -> bool {
    info.live_registrations > 0
}

fn find<'m>(members: &'m [GroupInfo], group: &GroupName) -> Option<&'m GroupInfo> {
    members.iter().find(|info| info.group == *group)
}

#[cfg(test)]
#[path = "group_selection_test.rs"]
mod group_selection_test;
