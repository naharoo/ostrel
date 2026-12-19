use ostrel_config::ConfigDuration;
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::group_selection::Mode as SelectionMode;

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::{PolicyField, SourceLayer};

/// `GROUP_SELECTION_UNICAST_ONLY`, `PREFERRED_NEEDS_GROUPS`, `TARGET_ONLY_TARGETED` and the instance preference rules. A group selection is set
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
    found.extend(instance_preference(op));
    found
}

/// The longest wait of an instance preference: a call that nobody preferred waits this long for a claimer it prefers.
const MAX_PREFER_WAIT: ConfigDuration = ConfigDuration::from_mins(1);

/// `INSTANCE_PREFERENCE_UNICAST_ONLY` and `INSTANCE_PREFERENCE_WAIT`. Labels preferred by a call set the preference;
/// a wait without labels is ignored. A Broadcast op that inherits a preference from its service or the cluster
/// ignores it, as a streaming option a request-response op inherits is ignored: only a preference the op sets
/// itself is refused there.
fn instance_preference(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let policy = op.policy();
    let selection = &policy.group_selection;
    let mut found = Vec::new();
    if selection.prefer_instance_labels.value.is_empty() {
        return found;
    }
    if policy.dispatch.value != Dispatch::Unicast {
        if selection.prefer_instance_labels.source == SourceLayer::Op {
            found.push(op.violation(
                SemanticRule::InstancePreferenceUnicastOnly,
                PolicyField::GroupSelectionPreferInstanceLabels.path(),
                selection.prefer_instance_labels.source,
                format!(
                    "an instance preference the op sets requires `UNICAST` dispatch, not `{}`",
                    policy.dispatch.value.as_str_name()
                ),
            ));
        }
        return found;
    }
    let wait = selection.prefer_instance_wait.value;
    if wait == ConfigDuration::ZERO || wait > MAX_PREFER_WAIT {
        found.push(op.violation(
            SemanticRule::InstancePreferenceWait,
            PolicyField::GroupSelectionPreferInstanceWait.path(),
            selection.prefer_instance_wait.source,
            format!(
                "the wait of an instance preference must be above zero and at most {MAX_PREFER_WAIT}, not {wait}"
            ),
        ));
    }
    found
}

#[cfg(test)]
#[path = "group_selection_test.rs"]
mod group_selection_test;
