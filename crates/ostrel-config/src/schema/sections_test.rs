use super::*;
use crate::test_support::{parse_section, parse_with, section_error};
use crate::{ByteSize, CelExpression, ConfigDuration, Location, OpGlob};
use ostrel_gateway_proto::identifiers::GroupName;

fn glob(pattern: &str) -> OpGlob {
    pattern.parse().expect("test op glob is valid")
}

fn group(name: &str) -> GroupName {
    name.parse().expect("test group name is valid")
}

#[test]
fn responders_defaults_match_the_spec() {
    let responders: RespondersConfig = parse_section("{}");
    assert_eq!(
        responders,
        RespondersConfig {
            lease_ttl: ConfigDuration::from_secs(30),
            heartbeat_interval: ConfigDuration::from_secs(10),
            max_registrations_per_session: 64,
        }
    );
}

#[test]
fn groups_have_no_overrides_by_default() {
    let groups: GroupsConfig = parse_section("{}");
    assert_eq!(groups.overrides, []);
}

#[test]
fn group_override_is_read() {
    let groups: GroupsConfig = parse_section(
        "overrides:\n  - { ops: [\"acme.orders.v1.*\"], group: billing, group_max_in_flight: 40 }\n",
    );
    assert_eq!(
        groups.overrides,
        [GroupOverride {
            ops: vec![glob("acme.orders.v1.*")],
            group: group("billing"),
            group_max_in_flight: 40
        }]
    );
}

#[test]
fn group_override_requires_every_field() {
    for (yaml, expected) in [
        (
            "overrides: [{ group: g, group_max_in_flight: 1 }]\n",
            "missing field `ops`",
        ),
        (
            "overrides: [{ ops: [a], group_max_in_flight: 1 }]\n",
            "missing field `group`",
        ),
        (
            "overrides: [{ ops: [a], group: g }]\n",
            "missing field `group_max_in_flight`",
        ),
    ] {
        let error = section_error::<GroupsConfig>(yaml);
        assert_eq!(error.message(), expected);
    }
}

#[test]
fn tenancy_defaults_to_user_tenant_then_client_label() {
    let tenancy: TenancyConfig = parse_section("{}");
    assert_eq!(
        tenancy.tenant,
        CelExpression::new(
            "has(user.tenant) ? user.tenant : (\"tenant\" in client.labels ? client.labels[\"tenant\"] : \"\")"
        )
    );
}

#[test]
fn metadata_defaults_match_the_spec() {
    let metadata: MetadataConfig = parse_section("{}");
    assert_eq!(
        metadata,
        MetadataConfig {
            allowed_prefixes: vec!["x-ostrel-meta-".to_owned()],
            max_entries: 32,
            max_total_bytes: ByteSize::from_kib(8),
        }
    );
}

#[test]
fn registry_defaults_match_the_spec() {
    let registry: RegistryConfig = parse_section("{}");
    assert_eq!(
        registry,
        RegistryConfig {
            retained_revisions: 20,
            ownership: Vec::new()
        }
    );
}

#[test]
fn registry_ownership_rule_is_read() {
    let registry: RegistryConfig = parse_section(
        "ownership:\n  - prefix: acme.orders.\n    allow: \"'team-orders' in control.groups\"\n",
    );
    assert_eq!(
        registry.ownership,
        [OwnershipRule {
            prefix: "acme.orders.".to_owned(),
            allow: CelExpression::new("'team-orders' in control.groups")
        }]
    );
}

#[test]
fn rate_quota_is_read_with_exact_mode_by_default() {
    let quota: QuotaConfig = parse_section(
        "name: tenant-rate\nops: [\"acme.*\"]\nkind: rate\nkey: tenant\nrate_per_second: 200\nburst: 400\n",
    );
    assert_eq!(
        quota,
        QuotaConfig {
            name: "tenant-rate".to_owned(),
            ops: vec![glob("acme.*")],
            kind: QuotaKind::Rate,
            key: CelExpression::new("tenant"),
            rate_per_second: Some(200.0),
            burst: Some(400),
            max_in_flight: None,
            mode: QuotaMode::Exact,
        }
    );
}

#[test]
fn concurrency_quota_in_local_mode_is_read() {
    let quota: QuotaConfig = parse_section(
        "name: q\nops: [\"a.*\"]\nkind: concurrency\nkey: user.subject\nmax_in_flight: 5\nmode: local\n",
    );
    assert_eq!(
        (quota.kind, quota.max_in_flight, quota.mode),
        (QuotaKind::Concurrency, Some(5), QuotaMode::Local)
    );
}

#[test]
fn quota_requires_name_ops_kind_and_key() {
    for (yaml, expected) in [
        ("ops: [a]\nkind: rate\nkey: k\n", "missing field `name`"),
        ("name: q\nkind: rate\nkey: k\n", "missing field `ops`"),
        ("name: q\nops: [a]\nkey: k\n", "missing field `kind`"),
        ("name: q\nops: [a]\nkind: rate\n", "missing field `key`"),
    ] {
        let error = section_error::<QuotaConfig>(yaml);
        assert_eq!(error.message(), expected);
    }
}

#[test]
fn unknown_quota_kind_is_rejected() {
    let error = section_error::<QuotaConfig>("name: q\nops: [a]\nkind: bandwidth\nkey: k\n");
    assert_eq!(
        error.message(),
        "invalid value: string \"bandwidth\", expected one of `rate`, `concurrency`"
    );
}

#[test]
fn audit_defaults_match_the_spec() {
    let audit: AuditConfig = parse_section("{}");
    assert_eq!(
        audit,
        AuditConfig {
            store_in_backend: true,
            retention: ConfigDuration::from_hours(168)
        }
    );
}

#[test]
fn sdk_defaults_match_the_spec() {
    let sdk: SdkConfig = parse_section("{}");
    assert_eq!(
        sdk,
        SdkConfig {
            supported_minor_window: 4
        }
    );
}

#[test]
fn group_override_with_an_invalid_group_name_is_a_parse_error_at_its_key() {
    let error = parse_with(
        "groups:\n  overrides:\n    - ops: [\"acme.*\"]\n      group: Billing\n      group_max_in_flight: 4\n",
    )
    .expect_err("group name is invalid");

    assert_eq!(
        error.message(),
        "invalid value: string \"Billing\", expected a group name (group name must start with a lowercase ASCII letter or digit, found 'B')"
    );
    assert_eq!(
        error.location(),
        Some(Location {
            line: 12,
            column: 7
        })
    );
}

#[test]
fn group_override_with_an_invalid_op_glob_is_a_parse_error_at_its_entry() {
    let error = parse_with(
        "groups:\n  overrides:\n    - ops:\n        - acme.*\n        - \"acme.**\"\n      group: billing\n      group_max_in_flight: 4\n",
    )
    .expect_err("op glob is invalid");

    assert_eq!(
        error.message(),
        "invalid value: string \"acme.**\", expected an op glob (`**` is not supported; a single `*` already matches across `.` and `/`)"
    );
    assert_eq!(
        error.location(),
        Some(Location {
            line: 13,
            column: 11
        })
    );
}

#[test]
fn quota_with_an_invalid_op_glob_is_a_parse_error_at_its_entry() {
    let error = parse_with(
        "quotas:\n  - name: q\n    ops:\n      - acme.*\n      - \"\"\n    kind: rate\n    key: tenant\n",
    )
    .expect_err("op glob is empty");

    assert_eq!(
        error.message(),
        "invalid value: string \"\", expected an op glob (an op glob must not be empty)"
    );
    assert_eq!(
        error.location(),
        Some(Location {
            line: 13,
            column: 9
        })
    );
}

#[test]
fn quota_kinds_are_named_as_in_config() {
    crate::test_support::assert_named(QuotaKind::ALL, QuotaKind::name, &["rate", "concurrency"]);
}

#[test]
fn quota_modes_are_named_as_in_config() {
    crate::test_support::assert_named(QuotaMode::ALL, QuotaMode::name, &["exact", "local"]);
}
