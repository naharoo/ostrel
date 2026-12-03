use crate::test_support::{parse_section, valid_config, violation, violations};
use crate::{ClusterConfig, Condition, OpGlobError, QuotaConfig, QuotaKind, ViolationKind};

fn quota(yaml: &str) -> QuotaConfig {
    parse_section(yaml)
}

fn rate_quota() -> QuotaConfig {
    quota(
        "{ name: tenant-rate, ops: [\"acme.*\"], kind: rate, key: tenant, rate_per_second: 100, burst: 200 }",
    )
}

fn concurrency_quota() -> QuotaConfig {
    quota(
        "{ name: reports, ops: [\"acme.reports.v1.Reports/*\"], kind: concurrency, key: user.subject, max_in_flight: 5 }",
    )
}

fn with_quotas(quotas: Vec<QuotaConfig>) -> ClusterConfig {
    let mut config = valid_config();
    config.quotas = quotas;
    config
}

fn required_for(kind: QuotaKind) -> ViolationKind {
    ViolationKind::Required {
        when: Condition::QuotaKindIs(kind),
    }
}

fn not_allowed_for(kind: QuotaKind) -> ViolationKind {
    ViolationKind::NotAllowed {
        when: Condition::QuotaKindIs(kind),
    }
}

fn pairs<const N: usize>(items: [(&str, ViolationKind); N]) -> Vec<(String, ViolationKind)> {
    items.map(|(key, kind)| (key.to_owned(), kind)).to_vec()
}

#[test]
fn accepts_rate_and_concurrency_quotas() {
    assert_eq!(
        violations(&with_quotas(vec![rate_quota(), concurrency_quota()])),
        []
    );
}

#[test]
fn rejects_empty_quota_name() {
    let mut nameless = rate_quota();
    nameless.name = String::new();
    assert_eq!(
        violations(&with_quotas(vec![nameless])),
        violation("quotas[0].name", ViolationKind::Empty)
    );
}

#[test]
fn rejects_duplicate_quota_names() {
    let mut second = concurrency_quota();
    second.name = "tenant-rate".to_owned();
    assert_eq!(
        violations(&with_quotas(vec![rate_quota(), second])),
        violation(
            "quotas[1].name",
            ViolationKind::Duplicate {
                first_key: "quotas[0].name".to_owned()
            }
        )
    );
}

#[test]
fn rejects_quota_without_op_globs() {
    let mut unscoped = rate_quota();
    unscoped.ops.clear();
    assert_eq!(
        violations(&with_quotas(vec![unscoped])),
        violation("quotas[0].ops", ViolationKind::Empty)
    );
}

#[test]
fn rejects_invalid_quota_op_glob() {
    let mut invalid = rate_quota();
    invalid.ops = vec!["acme.*".to_owned(), String::new()];
    assert_eq!(
        violations(&with_quotas(vec![invalid])),
        violation(
            "quotas[0].ops[1]",
            ViolationKind::InvalidOpGlob(OpGlobError::Empty)
        )
    );
}

#[test]
fn rate_quota_requires_rate_and_burst() {
    let mut incomplete = rate_quota();
    incomplete.rate_per_second = None;
    incomplete.burst = None;
    assert_eq!(
        violations(&with_quotas(vec![incomplete])),
        pairs([
            ("quotas[0].rate_per_second", required_for(QuotaKind::Rate)),
            ("quotas[0].burst", required_for(QuotaKind::Rate)),
        ])
    );
}

#[test]
fn rate_quota_rejects_max_in_flight() {
    let mut mixed = rate_quota();
    mixed.max_in_flight = Some(5);
    assert_eq!(
        violations(&with_quotas(vec![mixed])),
        violation("quotas[0].max_in_flight", not_allowed_for(QuotaKind::Rate))
    );
}

#[test]
fn rate_must_be_a_positive_finite_number() {
    for rate in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut invalid = rate_quota();
        invalid.rate_per_second = Some(rate);
        assert_eq!(
            violations(&with_quotas(vec![invalid])),
            violation("quotas[0].rate_per_second", ViolationKind::NotPositive),
            "{rate}"
        );
    }
}

#[test]
fn rejects_zero_burst() {
    let mut invalid = rate_quota();
    invalid.burst = Some(0);
    assert_eq!(
        violations(&with_quotas(vec![invalid])),
        violation("quotas[0].burst", ViolationKind::NotPositive)
    );
}

#[test]
fn concurrency_quota_requires_max_in_flight() {
    let mut incomplete = concurrency_quota();
    incomplete.max_in_flight = None;
    assert_eq!(
        violations(&with_quotas(vec![incomplete])),
        violation(
            "quotas[0].max_in_flight",
            required_for(QuotaKind::Concurrency)
        )
    );
}

#[test]
fn concurrency_quota_rejects_rate_and_burst() {
    let mut mixed = concurrency_quota();
    mixed.rate_per_second = Some(10.0);
    mixed.burst = Some(10);
    assert_eq!(
        violations(&with_quotas(vec![mixed])),
        pairs([
            (
                "quotas[0].rate_per_second",
                not_allowed_for(QuotaKind::Concurrency)
            ),
            ("quotas[0].burst", not_allowed_for(QuotaKind::Concurrency)),
        ])
    );
}

#[test]
fn rejects_zero_max_in_flight() {
    let mut invalid = concurrency_quota();
    invalid.max_in_flight = Some(0);
    assert_eq!(
        violations(&with_quotas(vec![invalid])),
        violation("quotas[0].max_in_flight", ViolationKind::NotPositive)
    );
}
