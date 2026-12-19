use ostrel_config::{CelExpression, QuotaConfig, QuotaKind, QuotaMode};
use ostrel_gateway_proto::ostrel::{Quota, quota};
use ostrel_registry::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};

use super::*;
use crate::test_support::op;

const CREATE: &str = "acme.orders.v1.Orders/Create";

fn cluster_rate(name: &str, ops: &str) -> QuotaConfig {
    QuotaConfig {
        name: name.to_owned(),
        ops: vec![ops.parse().unwrap()],
        kind: QuotaKind::Rate,
        key: CelExpression::new("tenant"),
        rate_per_second: Some(10.0),
        burst: Some(20),
        max_in_flight: None,
        mode: QuotaMode::Exact,
    }
}

fn cluster_slots(name: &str, ops: &str, limit: u32, mode: QuotaMode) -> QuotaConfig {
    QuotaConfig {
        name: name.to_owned(),
        ops: vec![ops.parse().unwrap()],
        kind: QuotaKind::Concurrency,
        key: CelExpression::new("client.id"),
        rate_per_second: None,
        burst: None,
        max_in_flight: Some(limit),
        mode,
    }
}

fn op_rate(name: &str) -> Quota {
    Quota {
        name: name.to_owned(),
        kind: quota::Kind::Rate.into(),
        key: "request.order_id".to_owned(),
        rate_per_second: Some(2.5),
        burst: Some(4),
        max_in_flight: None,
        mode: quota::Mode::Unspecified.into(),
    }
}

fn policy_with(quotas: Vec<Quota>) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.quotas = Sourced::new(quotas, SourceLayer::Op);
    policy
}

fn applicable(
    policy: &EffectiveOpPolicy,
    cluster: &[QuotaConfig],
) -> Result<Vec<QuotaDefinition>, QuotaDefinitionError> {
    applicable_quotas(&op(CREATE), policy, cluster)
}

#[test]
fn an_op_no_quota_names_has_no_quota() {
    let cluster = [cluster_rate("billing-rate", "acme.billing.*")];

    assert_eq!(applicable(&builtin_policy(), &cluster), Ok(Vec::new()));
}

#[test]
fn a_cluster_quota_applies_to_the_ops_its_globs_match_and_only_to_them() {
    let cluster = [
        cluster_rate("billing-rate", "acme.billing.*"),
        cluster_rate("orders-rate", "acme.orders.*"),
        cluster_rate("exact-op", "acme.orders.v1.Orders/Create"),
        cluster_rate("other-op", "acme.orders.v1.Orders/Cancel"),
    ];

    let names: Vec<String> = applicable(&builtin_policy(), &cluster)
        .unwrap()
        .into_iter()
        .map(|definition| definition.name)
        .collect();

    assert_eq!(names, ["orders-rate", "exact-op"]);
}

#[test]
fn every_glob_of_a_cluster_quota_is_tried() {
    let mut quota = cluster_rate("two-globs", "acme.billing.*");
    quota.ops.push("acme.orders.*".parse().unwrap());

    assert_eq!(
        applicable(&builtin_policy(), &[quota]).unwrap().len(),
        1,
        "the second glob matches"
    );
}

#[test]
fn a_rate_quota_carries_its_rate_burst_and_exact_mode() {
    let cluster = [cluster_rate("orders-rate", "acme.orders.*")];

    assert_eq!(
        applicable(&builtin_policy(), &cluster).unwrap(),
        vec![QuotaDefinition {
            name: "orders-rate".to_owned(),
            key: CelExpression::new("tenant"),
            terms: QuotaTerms::Rate {
                rate_per_second: 10.0,
                burst: 20
            },
            enforcement: Enforcement::Exact,
            source: QuotaSource::Cluster,
        }]
    );
}

#[test]
fn a_concurrency_quota_carries_its_limit_and_its_local_mode() {
    let cluster = [cluster_slots(
        "orders-slots",
        "acme.orders.*",
        5,
        QuotaMode::Local,
    )];

    assert_eq!(
        applicable(&builtin_policy(), &cluster).unwrap(),
        vec![QuotaDefinition {
            name: "orders-slots".to_owned(),
            key: CelExpression::new("client.id"),
            terms: QuotaTerms::Concurrency { max_in_flight: 5 },
            enforcement: Enforcement::Local,
            source: QuotaSource::Cluster,
        }]
    );
}

#[test]
fn an_op_quota_with_no_mode_is_enforced_exactly() {
    let policy = policy_with(vec![op_rate("per-order")]);

    assert_eq!(
        applicable(&policy, &[]).unwrap(),
        vec![QuotaDefinition {
            name: "per-order".to_owned(),
            key: CelExpression::new("request.order_id"),
            terms: QuotaTerms::Rate {
                rate_per_second: 2.5,
                burst: 4
            },
            enforcement: Enforcement::Exact,
            source: QuotaSource::Op,
        }]
    );
}

#[test]
fn an_op_quota_in_local_mode_is_enforced_locally() {
    let mut local = op_rate("per-order");
    local.mode = quota::Mode::Local.into();

    let definitions = applicable(&policy_with(vec![local]), &[]).unwrap();

    assert_eq!(definitions[0].enforcement, Enforcement::Local);
}

#[test]
fn the_quotas_of_the_cluster_come_before_those_of_the_op_and_each_keeps_its_order() {
    let cluster = [
        cluster_rate("cluster-b", "acme.orders.*"),
        cluster_rate("cluster-a", "acme.orders.*"),
    ];
    let policy = policy_with(vec![op_rate("op-b"), op_rate("op-a")]);

    let names: Vec<String> = applicable(&policy, &cluster)
        .unwrap()
        .into_iter()
        .map(|definition| definition.name)
        .collect();

    assert_eq!(names, ["cluster-b", "cluster-a", "op-b", "op-a"]);
}

#[test]
fn a_quota_named_by_the_cluster_and_by_the_op_is_refused() {
    let cluster = [cluster_rate("shared", "acme.orders.*")];
    let policy = policy_with(vec![op_rate("shared")]);

    assert_eq!(
        applicable(&policy, &cluster),
        Err(QuotaDefinitionError::NamedTwice {
            quota: "shared".to_owned()
        })
    );
}

#[test]
fn a_quota_the_op_names_twice_is_refused() {
    let policy = policy_with(vec![op_rate("twice"), op_rate("twice")]);

    assert_eq!(
        applicable(&policy, &[]),
        Err(QuotaDefinitionError::NamedTwice {
            quota: "twice".to_owned()
        })
    );
}

#[test]
fn a_cluster_quota_of_another_op_named_like_the_ops_quota_does_not_clash() {
    let cluster = [cluster_rate("shared", "acme.billing.*")];
    let policy = policy_with(vec![op_rate("shared")]);

    assert_eq!(applicable(&policy, &cluster).unwrap().len(), 1);
}

#[test]
fn terms_no_limiter_can_enforce_are_refused_naming_the_quota() {
    let broken_cluster = |change: fn(&mut QuotaConfig)| {
        let mut quota = cluster_rate("broken", "acme.orders.*");
        change(&mut quota);
        applicable(&builtin_policy(), &[quota])
    };
    let broken_op = |change: fn(&mut Quota)| {
        let mut quota = op_rate("broken");
        change(&mut quota);
        applicable(&policy_with(vec![quota]), &[])
    };
    let named = |problem: fn(String) -> QuotaDefinitionError| problem("broken".to_owned());

    assert_eq!(
        [
            broken_cluster(|quota| quota.rate_per_second = None),
            broken_cluster(|quota| quota.rate_per_second = Some(0.0)),
            broken_cluster(|quota| quota.rate_per_second = Some(f64::NAN)),
            broken_cluster(|quota| quota.rate_per_second = Some(f64::INFINITY)),
            broken_cluster(|quota| quota.burst = None),
            broken_cluster(|quota| quota.burst = Some(0)),
            broken_op(|quota| quota.rate_per_second = Some(-1.0)),
            broken_op(|quota| quota.burst = Some(0)),
            broken_op(|quota| quota.kind = quota::Kind::Unspecified.into()),
            broken_op(|quota| quota.kind = 77),
            broken_op(|quota| quota.mode = 77),
            broken_op(|quota| {
                quota.kind = quota::Kind::Concurrency.into();
                quota.max_in_flight = Some(0);
            }),
            broken_op(|quota| {
                quota.kind = quota::Kind::Concurrency.into();
                quota.max_in_flight = None;
            }),
        ],
        [
            Err(named(|quota| QuotaDefinitionError::RateNotPositive {
                quota
            })),
            Err(named(|quota| QuotaDefinitionError::RateNotPositive {
                quota
            })),
            Err(named(|quota| QuotaDefinitionError::RateNotPositive {
                quota
            })),
            Err(named(|quota| QuotaDefinitionError::RateNotPositive {
                quota
            })),
            Err(named(|quota| QuotaDefinitionError::BurstNotPositive {
                quota
            })),
            Err(named(|quota| QuotaDefinitionError::BurstNotPositive {
                quota
            })),
            Err(named(|quota| QuotaDefinitionError::RateNotPositive {
                quota
            })),
            Err(named(|quota| QuotaDefinitionError::BurstNotPositive {
                quota
            })),
            Err(named(|quota| QuotaDefinitionError::KindNotKnown { quota })),
            Err(named(|quota| QuotaDefinitionError::KindNotKnown { quota })),
            Err(named(|quota| QuotaDefinitionError::ModeNotKnown { quota })),
            Err(named(|quota| QuotaDefinitionError::LimitNotPositive {
                quota
            })),
            Err(named(|quota| QuotaDefinitionError::LimitNotPositive {
                quota
            })),
        ]
    );
}

#[test]
fn a_quota_whose_glob_misses_the_op_is_not_checked_for_broken_terms() {
    let mut quota = cluster_rate("broken", "acme.billing.*");
    quota.rate_per_second = None;

    assert_eq!(applicable(&builtin_policy(), &[quota]), Ok(Vec::new()));
}

#[test]
fn the_error_names_the_quota_and_what_is_wrong() {
    assert_eq!(
        QuotaDefinitionError::LimitNotPositive {
            quota: "slots".to_owned()
        }
        .to_string(),
        "quota `slots` is a concurrency quota and allows no call in flight"
    );
}

#[test]
fn a_rate_above_one_call_per_microsecond_is_refused_and_one_call_per_microsecond_is_not() {
    let rate = |rate_per_second: f64| {
        let mut quota = cluster_rate("fast", "acme.orders.*");
        quota.rate_per_second = Some(rate_per_second);
        applicable(&builtin_policy(), &[quota]).map(|definitions| definitions.len())
    };

    assert_eq!(rate(1_000_000.0), Ok(1));
    assert_eq!(
        rate(1_000_001.0),
        Err(QuotaDefinitionError::RateTooFine {
            quota: "fast".to_owned()
        })
    );
}

#[test]
fn a_burst_that_spans_more_than_a_year_at_its_rate_is_refused_and_one_that_spans_a_year_is_not() {
    let burst = |burst: u32| {
        let mut quota = cluster_rate("wide", "acme.orders.*");
        quota.rate_per_second = Some(0.001);
        quota.burst = Some(burst);
        applicable(&builtin_policy(), &[quota]).map(|definitions| definitions.len())
    };

    assert_eq!(burst(31_622), Ok(1));
    assert_eq!(
        burst(31_623),
        Err(QuotaDefinitionError::RateOutOfRange {
            quota: "wide".to_owned()
        })
    );
}

#[test]
fn the_errors_of_a_rate_no_limiter_can_hold_say_what_is_wrong() {
    assert_eq!(
        [
            QuotaDefinitionError::RateTooFine {
                quota: "fast".to_owned()
            }
            .to_string(),
            QuotaDefinitionError::RateOutOfRange {
                quota: "wide".to_owned()
            }
            .to_string(),
        ],
        [
            "quota `fast` is a rate quota above one call per microsecond",
            "quota `wide` is a rate quota whose burst spans more than a year at its rate",
        ]
    );
}
