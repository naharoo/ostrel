use ostrel_proto::ostrel::{Quota, quota};

use super::*;
use crate::op_policy::{SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

const QUOTAS_PATH: &str = "acme.orders.v1.Orders/Create#ostrel.op.quotas";

fn quota_violations(quotas: Vec<Quota>) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.quotas = from_op(quotas);
    violations(&ResolvedOp::new(&method, &policy))
}

fn rate(name: &str, rate_per_second: Option<f64>, burst: Option<u32>) -> Quota {
    Quota {
        name: name.to_owned(),
        kind: quota::Kind::Rate.into(),
        key: "tenant".to_owned(),
        rate_per_second,
        burst,
        ..Quota::default()
    }
}

fn concurrency(name: &str, max_in_flight: Option<u32>) -> Quota {
    Quota {
        name: name.to_owned(),
        kind: quota::Kind::Concurrency.into(),
        key: "tenant".to_owned(),
        max_in_flight,
        ..Quota::default()
    }
}

fn messages(quotas: Vec<Quota>) -> Vec<String> {
    quota_violations(quotas)
        .into_iter()
        .map(|violation| {
            assert_eq!(violation.rule, SemanticRule::QuotaDefinition);
            assert_eq!(violation.path.as_str(), QUOTAS_PATH);
            violation.message
        })
        .collect()
}

#[test]
fn op_without_quotas_passes() {
    assert_eq!(quota_violations(Vec::new()), []);
}

#[test]
fn quotas_at_their_minimums_pass() {
    let mut local = concurrency("local", Some(1));
    local.mode = quota::Mode::Local.into();
    let mut exact = rate("exact", Some(f64::MIN_POSITIVE), Some(1));
    exact.mode = quota::Mode::Exact.into();

    assert_eq!(quota_violations(vec![exact, local]), []);
}

#[test]
fn rate_quota_without_a_positive_finite_rate_breaks_quota_definition() {
    for (rate_per_second, shown) in [
        (None, "but it is unset"),
        (Some(0.0), "not 0"),
        (Some(-1.0), "not -1"),
        (Some(f64::NAN), "not NaN"),
        (Some(f64::INFINITY), "not inf"),
    ] {
        assert_eq!(
            messages(vec![rate("per-tenant", rate_per_second, Some(1))]),
            [format!(
                "quota `per-tenant`: `RATE` requires a finite `rate_per_second` greater than 0, {shown}"
            )],
            "rate_per_second {rate_per_second:?}"
        );
    }
}

#[test]
fn rate_quota_without_a_burst_of_one_breaks_quota_definition() {
    assert_eq!(
        messages(vec![rate("per-tenant", Some(1.0), None)]),
        ["quota `per-tenant`: `RATE` requires `burst` of at least 1, but it is unset"]
    );
    assert_eq!(
        messages(vec![rate("per-tenant", Some(1.0), Some(0))]),
        ["quota `per-tenant`: `RATE` requires `burst` of at least 1, not 0"]
    );
}

#[test]
fn concurrency_quota_without_a_limit_of_one_breaks_quota_definition() {
    assert_eq!(
        messages(vec![concurrency("in-flight", None)]),
        [
            "quota `in-flight`: `CONCURRENCY` requires `max_in_flight` of at least 1, but it is unset"
        ]
    );
    assert_eq!(
        messages(vec![concurrency("in-flight", Some(0))]),
        ["quota `in-flight`: `CONCURRENCY` requires `max_in_flight` of at least 1, not 0"]
    );
}

#[test]
fn quota_without_a_kind_breaks_quota_definition() {
    let mut no_kind = concurrency("in-flight", Some(1));
    no_kind.kind = quota::Kind::Unspecified.into();

    assert_eq!(
        messages(vec![no_kind]),
        ["quota `in-flight` has no `kind`; set `RATE` or `CONCURRENCY`"]
    );
}

#[test]
fn quota_with_an_unknown_kind_or_mode_breaks_quota_definition() {
    let mut unknown_kind = concurrency("in-flight", Some(1));
    unknown_kind.kind = 9;
    let mut unknown_mode = concurrency("per-tenant", Some(1));
    unknown_mode.mode = 7;

    assert_eq!(
        messages(vec![unknown_kind, unknown_mode]),
        [
            "quota `in-flight` has unknown `kind` 9",
            "quota `per-tenant` has unknown `mode` 7",
        ]
    );
}

#[test]
fn every_broken_quota_is_reported_at_the_service_defaults() {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.quotas = Sourced::new(
        vec![
            rate("per-tenant", None, Some(0)),
            concurrency("ok", Some(3)),
            concurrency("in-flight", Some(0)),
        ],
        SourceLayer::Service,
    );

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [
            (
                SemanticRule::QuotaDefinition,
                "acme.orders.v1.Orders#ostrel.service_defaults.quotas",
                "quota `per-tenant`: `RATE` requires a finite `rate_per_second` greater than 0, but it is unset"
            ),
            (
                SemanticRule::QuotaDefinition,
                "acme.orders.v1.Orders#ostrel.service_defaults.quotas",
                "quota `per-tenant`: `RATE` requires `burst` of at least 1, not 0"
            ),
            (
                SemanticRule::QuotaDefinition,
                "acme.orders.v1.Orders#ostrel.service_defaults.quotas",
                "quota `in-flight`: `CONCURRENCY` requires `max_in_flight` of at least 1, not 0"
            ),
        ]
    );
}

#[test]
fn a_rate_above_one_call_per_microsecond_breaks_quota_definition_and_one_call_per_microsecond_passes() {
    assert_eq!(
        messages(vec![rate("fast", Some(1_000_000.0), Some(1))]),
        Vec::<String>::new()
    );
    assert_eq!(
        messages(vec![rate("faster", Some(1_000_000.5), Some(1))]),
        ["quota `faster`: a rate may not exceed one call per microsecond"]
    );
}

#[test]
fn a_burst_that_spans_more_than_a_year_at_its_rate_breaks_quota_definition_and_a_year_passes() {
    assert_eq!(
        messages(vec![rate("year", Some(1.0), Some(31_622_400))]),
        Vec::<String>::new()
    );
    assert_eq!(
        messages(vec![rate("longer", Some(1.0), Some(31_622_401))]),
        ["quota `longer`: a burst at this rate spans more than a year"]
    );
}

#[test]
fn a_rate_that_is_not_a_number_above_zero_is_reported_once_not_also_as_out_of_range() {
    assert_eq!(
        messages(vec![rate("none", Some(0.0), Some(1))]),
        ["quota `none`: `RATE` requires a finite `rate_per_second` greater than 0, not 0"]
    );
}

#[test]
fn a_quota_named_twice_in_an_op_breaks_quota_definition_once() {
    assert_eq!(
        messages(vec![
            concurrency("slots", Some(1)),
            rate("per-tenant", Some(1.0), Some(1)),
            concurrency("slots", Some(2)),
            concurrency("slots", Some(3)),
        ]),
        ["quota `slots` is named twice in the op"]
    );
    assert_eq!(
        messages(vec![
            concurrency("slots", Some(1)),
            concurrency("more-slots", Some(2)),
        ]),
        Vec::<String>::new()
    );
}
