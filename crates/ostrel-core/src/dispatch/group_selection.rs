//! Group selection: which group of an op's membership a unicast call goes to.

use std::num::NonZeroUsize;

use ostrel_backend::types::GroupInfo;
use ostrel_proto::identifiers::{GroupName, GroupNameError};
use ostrel_proto::ostrel::group_selection::Mode;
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

/// Which of a call's candidate groups `ANY` selection takes: a draw answering a number below the bound it is
/// given. A number at or above the bound wraps, so no draw selects outside the candidates.
pub struct GroupDraw<'a> {
    pub below: &'a dyn Fn(NonZeroUsize) -> usize,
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
    #[error("a TARGETED call is pinned to a group its record does not name")]
    TargetGroupUnknown,
}

impl GroupSelection {
    /// The selection a call's policy snapshot describes. A `TARGETED` snapshot carries the op's target
    /// expression, not the group the call was pinned to, which only its admission knew.
    pub(crate) fn of_snapshot(
        snapshot: &policy_snapshot::GroupSelection,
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
            Ok(Mode::Targeted) => Err(GroupSelectionError::TargetGroupUnknown),
            Ok(Mode::Unspecified) | Err(_) => Err(GroupSelectionError::UnknownMode {
                value: snapshot.mode,
            }),
        }
    }

    /// The groups the selection admits, in the order it prefers them: those with a live registration and
    /// advertised credits, or every group with a live registration when none advertises credits.
    pub fn candidates<'m>(&self, members: &'m [GroupInfo]) -> Vec<&'m GroupInfo> {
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
        let with_credits: Vec<&GroupInfo> = live
            .iter()
            .copied()
            .filter(|info| info.advertised_credits > 0)
            .collect();
        if with_credits.is_empty() {
            live
        } else {
            with_credits
        }
    }

    /// The group the call goes to: for `ANY` the candidate the draw names, otherwise the first candidate.
    pub fn select<'m>(
        &self,
        members: &'m [GroupInfo],
        draw: &GroupDraw<'_>,
    ) -> Option<&'m GroupInfo> {
        let candidates = self.candidates(members);
        let bound = NonZeroUsize::new(candidates.len())?;
        let index = match self {
            Self::Any => (draw.below)(bound) % bound,
            Self::Preferred(_) | Self::Targeted(_) => 0,
        };
        candidates.get(index).copied()
    }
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
