use crate::test_support::{parse_section, valid_config, violation, violations};
use crate::{ClusterConfig, GroupOverride, ViolationKind};

fn with_override(yaml: &str) -> ClusterConfig {
    let mut config = valid_config();
    config
        .groups
        .overrides
        .push(parse_section::<GroupOverride>(yaml));
    config
}

#[test]
fn accepts_a_valid_override() {
    let config = with_override(
        "{ ops: [\"acme.orders.v1.*\", \"acme.billing.v1.Billing/Charge\"], group: billing, group_max_in_flight: 40 }",
    );
    assert_eq!(violations(&config), []);
}

#[test]
fn rejects_override_without_op_globs() {
    let config = with_override("{ ops: [], group: billing, group_max_in_flight: 40 }");
    assert_eq!(
        violations(&config),
        violation("groups.overrides[0].ops", ViolationKind::Empty)
    );
}

#[test]
fn rejects_zero_group_max_in_flight() {
    let config = with_override("{ ops: [\"acme.*\"], group: billing, group_max_in_flight: 0 }");
    assert_eq!(
        violations(&config),
        violation(
            "groups.overrides[0].group_max_in_flight",
            ViolationKind::NotPositive
        )
    );
}
