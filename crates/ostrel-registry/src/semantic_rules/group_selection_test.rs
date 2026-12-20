use ostrel_config::{CelExpression, ConfigDuration};
use ostrel_gateway_proto::identifiers::GroupName;
use ostrel_gateway_proto::ostrel::{Dispatch, group_selection};

use super::*;
use crate::op_policy::{SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

fn group(name: &str) -> GroupName {
    name.parse().expect("test group name is valid")
}

fn create_violations(policy: &crate::op_policy::EffectiveOpPolicy) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    violations(&ResolvedOp::new(&method, policy))
}

#[test]
fn builtin_group_selection_passes_with_either_dispatch() {
    let mut policy = builtin_policy();

    assert_eq!(create_violations(&policy), []);

    policy.dispatch = from_op(Dispatch::Broadcast);
    assert_eq!(create_violations(&policy), []);
}

#[test]
fn preferred_with_groups_on_a_unicast_op_passes() {
    let mut policy = builtin_policy();
    policy.group_selection.mode = from_op(group_selection::Mode::Preferred);
    policy.group_selection.preferred = from_op(vec![group("eu"), group("us")]);

    assert_eq!(create_violations(&policy), []);
}

#[test]
fn targeted_with_and_without_a_target_on_a_unicast_op_passes() {
    let mut policy = builtin_policy();
    policy.group_selection.mode = from_op(group_selection::Mode::Targeted);

    assert_eq!(create_violations(&policy), []);

    policy.group_selection.target = from_op(Some(CelExpression::new("tenant")));
    assert_eq!(create_violations(&policy), []);
}

#[test]
fn group_selection_on_a_broadcast_op_breaks_group_selection_unicast_only() {
    let mut policy = builtin_policy();
    policy.dispatch = Sourced::new(Dispatch::Broadcast, SourceLayer::Service);
    policy.group_selection.mode = from_op(group_selection::Mode::Targeted);

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::GroupSelectionUnicastOnly,
            "acme.orders.v1.Orders/Create#ostrel.op.group_selection.mode",
            "group selection mode `TARGETED` requires `UNICAST` dispatch, not `BROADCAST`"
        )]
    );
}

#[test]
fn preferred_without_groups_breaks_preferred_needs_groups() {
    let mut policy = builtin_policy();
    policy.group_selection.mode =
        Sourced::new(group_selection::Mode::Preferred, SourceLayer::Service);

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::PreferredNeedsGroups,
            "acme.orders.v1.Orders/Create#ostrel.op.group_selection.preferred",
            "group selection mode `PREFERRED` requires at least one group in `group_selection.preferred`"
        )]
    );
}

#[test]
fn target_without_targeted_mode_breaks_target_only_targeted() {
    for mode in [group_selection::Mode::Any, group_selection::Mode::Preferred] {
        let mut policy = builtin_policy();
        policy.group_selection.mode = from_op(mode);
        policy.group_selection.preferred = from_op(vec![group("eu")]);
        policy.group_selection.target =
            Sourced::new(Some(CelExpression::new("tenant")), SourceLayer::Service);

        assert_eq!(
            described(&create_violations(&policy)),
            [(
                SemanticRule::TargetOnlyTargeted,
                "acme.orders.v1.Orders#ostrel.service_defaults.group_selection.target",
                format!(
                    "`group_selection.target` requires group selection mode `TARGETED`, not `{}`",
                    mode.as_str_name()
                )
                .as_str()
            )],
            "mode {mode:?}"
        );
    }
}

#[test]
fn every_group_selection_rule_is_reported_together() {
    let mut policy = builtin_policy();
    policy.dispatch = from_op(Dispatch::Broadcast);
    policy.group_selection.mode = from_op(group_selection::Mode::Preferred);
    policy.group_selection.target = from_op(Some(CelExpression::new("tenant")));

    let rules: Vec<SemanticRule> = create_violations(&policy)
        .into_iter()
        .map(|violation| violation.rule)
        .collect();

    assert_eq!(
        rules,
        [
            SemanticRule::GroupSelectionUnicastOnly,
            SemanticRule::PreferredNeedsGroups,
            SemanticRule::TargetOnlyTargeted,
        ]
    );
}

fn preferring(labels: &[(&str, &str)]) -> crate::op_policy::EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.group_selection.prefer_instance_labels = from_op(
        labels
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    );
    policy
}

#[test]
fn an_instance_preference_on_a_unicast_op_passes_whatever_the_group_selection_mode() {
    for mode in [
        group_selection::Mode::Any,
        group_selection::Mode::Preferred,
        group_selection::Mode::Targeted,
    ] {
        let mut policy = preferring(&[("zone", "b")]);
        policy.group_selection.mode = from_op(mode);
        policy.group_selection.preferred = from_op(vec![group("eu")]);

        assert_eq!(create_violations(&policy), [], "{mode:?}");
    }
}

#[test]
fn an_instance_preference_on_a_broadcast_op_breaks_instance_preference_unicast_only() {
    let mut policy = preferring(&[("zone", "b")]);
    policy.dispatch = Sourced::new(Dispatch::Broadcast, SourceLayer::Service);

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::InstancePreferenceUnicastOnly,
            "acme.orders.v1.Orders/Create#ostrel.op.group_selection.prefer_instance_labels",
            "an instance preference the op sets requires `UNICAST` dispatch, not `BROADCAST`"
        )]
    );
}

#[test]
fn an_instance_preference_a_broadcast_op_inherits_is_ignored_and_breaks_nothing_whatever_its_wait()
{
    for source in [SourceLayer::Service, SourceLayer::Cluster] {
        let mut policy = preferring(&[("zone", "b")]);
        policy.dispatch = from_op(Dispatch::Broadcast);
        policy.group_selection.prefer_instance_labels.source = source;
        policy.group_selection.prefer_instance_wait = Sourced::new(ConfigDuration::ZERO, source);

        assert_eq!(create_violations(&policy), [], "{source:?}");
    }
}

#[test]
fn a_wait_set_without_labels_is_no_preference_and_breaks_nothing_even_on_a_broadcast_op() {
    let mut policy = builtin_policy();
    policy.dispatch = from_op(Dispatch::Broadcast);
    policy.group_selection.prefer_instance_wait = from_op(ConfigDuration::ZERO);

    assert_eq!(create_violations(&policy), []);
}

#[test]
fn a_wait_set_without_labels_breaks_nothing_on_a_unicast_op_whatever_it_is() {
    let mut policy = builtin_policy();
    for wait in [ConfigDuration::ZERO, ConfigDuration::from_mins(5)] {
        policy.group_selection.prefer_instance_wait = from_op(wait);

        assert_eq!(create_violations(&policy), [], "{wait:?}");
    }
}

#[test]
fn a_wait_of_zero_or_above_a_minute_breaks_instance_preference_wait_and_the_bounds_pass() {
    let mut policy = preferring(&[("zone", "b")]);
    for (wait, message) in [
        (ConfigDuration::ZERO, "0s"),
        (ConfigDuration::from_secs(61), "1m1s"),
    ] {
        policy.group_selection.prefer_instance_wait = Sourced::new(wait, SourceLayer::Service);

        assert_eq!(
            described(&create_violations(&policy)),
            [(
                SemanticRule::InstancePreferenceWait,
                "acme.orders.v1.Orders#ostrel.service_defaults.group_selection.prefer_instance_wait",
                format!(
                    "the wait of an instance preference must be above zero and at most 1m, not {message}"
                )
                .as_str()
            )],
            "{message}"
        );
    }
    for wait in [
        ConfigDuration::from_millis(1),
        ConfigDuration::from_secs(60),
    ] {
        policy.group_selection.prefer_instance_wait = from_op(wait);
        assert_eq!(create_violations(&policy), [], "{wait:?}");
    }
}
