use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::group_selection::Mode as SelectionMode;

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `GROUP_SELECTION_UNICAST_ONLY`, `PREFERRED_NEEDS_GROUPS` and `TARGET_ONLY_TARGETED`. A group selection is set
/// when its mode is not `ANY`; groups under `preferred` select nothing without the `PREFERRED` mode.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let policy = op.policy();
    let selection = &policy.group_selection;
    let mode = &selection.mode;
    let mut found = Vec::new();
    if mode.value != SelectionMode::Any && policy.dispatch.value != Dispatch::Unicast {
        found.push(op.violation(
            SemanticRule::GroupSelectionUnicastOnly,
            PolicyField::GroupSelectionMode.path(),
            mode.source,
            format!(
                "group selection mode `{}` requires `UNICAST` dispatch, not `{}`",
                mode.value.as_str_name(),
                policy.dispatch.value.as_str_name()
            ),
        ));
    }
    if mode.value == SelectionMode::Preferred && selection.preferred.value.is_empty() {
        found.push(op.violation(
            SemanticRule::PreferredNeedsGroups,
            PolicyField::GroupSelectionPreferred.path(),
            selection.preferred.source,
            "group selection mode `PREFERRED` requires at least one group in `group_selection.preferred`"
                .to_owned(),
        ));
    }
    if selection.target.value.is_some() && mode.value != SelectionMode::Targeted {
        found.push(op.violation(
            SemanticRule::TargetOnlyTargeted,
            PolicyField::GroupSelectionTarget.path(),
            selection.target.source,
            format!(
                "`group_selection.target` requires group selection mode `TARGETED`, not `{}`",
                mode.value.as_str_name()
            ),
        ));
    }
    found
}

#[cfg(test)]
#[path = "group_selection_test.rs"]
mod group_selection_test;
