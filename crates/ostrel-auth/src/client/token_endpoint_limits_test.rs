use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::num::NonZeroU32;
use std::time::Duration;

use super::*;
use ostrel_config::{ClientAuthConfig, ViolationKind};

use crate::test_support::{at, client_auth_config};

const NOW: u64 = 1_800_000_000;
const SOURCE: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 7));

fn admit_sources(limits: &TokenEndpointLimits, source: IpAddr, times: u32) {
    for attempt in 0..times {
        assert_eq!(
            limits.admit_source(source, at(NOW)),
            Ok(()),
            "attempt {attempt}"
        );
    }
}

fn admit_clients(limits: &TokenEndpointLimits, client_id: &str, times: u32) {
    for attempt in 0..times {
        assert_eq!(
            limits.admit_client(client_id, at(NOW)),
            Ok(()),
            "attempt {attempt}"
        );
    }
}

const FIFTY_MILLIS: RateLimited = RateLimited {
    retry_after: Duration::from_millis(50),
};

#[test]
fn the_default_admits_a_burst_of_forty_per_source_at_twenty_per_second() {
    let limits = TokenEndpointLimits::default();
    admit_sources(&limits, SOURCE, 40);
    assert_eq!(limits.admit_source(SOURCE, at(NOW)), Err(FIFTY_MILLIS));
}

#[test]
fn the_default_admits_a_burst_of_forty_per_client_at_twenty_per_second() {
    let limits = TokenEndpointLimits::default();
    admit_clients(&limits, "legacy-batch", 40);
    assert_eq!(
        limits.admit_client("legacy-batch", at(NOW)),
        Err(FIFTY_MILLIS)
    );
}

#[test]
fn sources_are_limited_independently() {
    let limits = TokenEndpointLimits::default();
    admit_sources(&limits, SOURCE, 40);
    assert_eq!(
        limits.admit_source(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 8)), at(NOW)),
        Ok(())
    );
}

#[test]
fn clients_are_limited_independently() {
    let limits = TokenEndpointLimits::default();
    admit_clients(&limits, "legacy-batch", 40);
    assert_eq!(limits.admit_client("other", at(NOW)), Ok(()));
}

#[test]
fn a_source_and_a_client_with_the_same_text_do_not_share_a_limit() {
    let limits = TokenEndpointLimits::default();
    admit_sources(&limits, SOURCE, 40);
    assert_eq!(limits.admit_client("10.0.0.7", at(NOW)), Ok(()));
}

#[test]
fn an_ipv4_mapped_ipv6_source_shares_the_limit_of_its_ipv4_address() {
    let limits = TokenEndpointLimits::default();
    admit_sources(&limits, SOURCE, 40);
    let mapped = IpAddr::V6(Ipv4Addr::new(10, 0, 0, 7).to_ipv6_mapped());
    assert_eq!(limits.admit_source(mapped, at(NOW)), Err(FIFTY_MILLIS));
}

#[test]
fn ipv6_sources_are_limited_per_address() {
    let limits = TokenEndpointLimits::default();
    let first = IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1));
    admit_sources(&limits, first, 40);
    assert_eq!(limits.admit_source(first, at(NOW)), Err(FIFTY_MILLIS));
    let neighbour = IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 2));
    assert_eq!(limits.admit_source(neighbour, at(NOW)), Ok(()));
}

#[test]
fn a_custom_limit_applies_to_sources_and_clients() {
    let limits = TokenEndpointLimits::new(
        RateLimit::new(NonZeroU32::new(1).unwrap(), NonZeroU32::new(1).unwrap()).unwrap(),
    );
    let one_second = RateLimited {
        retry_after: Duration::from_secs(1),
    };
    assert_eq!(limits.admit_source(SOURCE, at(NOW)), Ok(()));
    assert_eq!(limits.admit_source(SOURCE, at(NOW)), Err(one_second));
    assert_eq!(limits.admit_client("a", at(NOW)), Ok(()));
    assert_eq!(limits.admit_client("a", at(NOW)), Err(one_second));
}

#[test]
fn the_limits_a_config_names_decide_the_burst_and_the_rate_of_both_buckets() {
    let limits = TokenEndpointLimits::from_config(&ClientAuthConfig {
        token_rate_per_second: 2,
        token_burst: 3,
        ..client_auth_config(Vec::new())
    })
    .unwrap();
    admit_sources(&limits, SOURCE, 3);
    admit_clients(&limits, "legacy-batch", 3);
    let half_a_second = RateLimited {
        retry_after: Duration::from_millis(500),
    };
    assert_eq!(limits.admit_source(SOURCE, at(NOW)), Err(half_a_second));
    assert_eq!(
        limits.admit_client("legacy-batch", at(NOW)),
        Err(half_a_second)
    );
}

fn refusal_of(rate: u32, burst: u32) -> Vec<(String, ViolationKind)> {
    TokenEndpointLimits::from_config(&ClientAuthConfig {
        token_rate_per_second: rate,
        token_burst: burst,
        ..client_auth_config(Vec::new())
    })
    .expect_err("the rules refuse these limits")
    .violations
    .iter()
    .map(|violation| (violation.key().to_owned(), violation.kind().clone()))
    .collect()
}

#[test]
fn a_zero_rate_or_burst_is_refused_and_never_read_as_the_default() {
    assert_eq!(
        refusal_of(0, 0),
        [
            (
                "auth.client.token_rate_per_second".to_owned(),
                ViolationKind::NotPositive
            ),
            (
                "auth.client.token_burst".to_owned(),
                ViolationKind::NotPositive
            ),
        ]
    );
    assert_eq!(
        refusal_of(20, 0),
        [(
            "auth.client.token_burst".to_owned(),
            ViolationKind::NotPositive
        )]
    );
    assert_eq!(
        refusal_of(0, 40),
        [(
            "auth.client.token_rate_per_second".to_owned(),
            ViolationKind::NotPositive
        )]
    );
}

#[test]
fn a_rate_over_the_ceiling_is_refused_by_the_constructor() {
    assert_eq!(
        refusal_of(4_000_000_000, 40),
        [(
            "auth.client.token_rate_per_second".to_owned(),
            ViolationKind::TooLarge { limit: 1_000_000 }
        )]
    );
}

#[test]
fn a_burst_over_the_ceiling_is_refused_by_the_constructor() {
    assert_eq!(
        refusal_of(20, 1_201),
        [(
            "auth.client.token_burst".to_owned(),
            ViolationKind::TooLarge { limit: 1_200 }
        )]
    );
    assert_eq!(
        refusal_of(1_000_000, u32::MAX),
        [(
            "auth.client.token_burst".to_owned(),
            ViolationKind::TooLarge { limit: 10_000 }
        )]
    );
}

#[test]
fn the_default_limits_are_the_limits_the_rules_allow() {
    let configured = TokenEndpointLimits::from_config(&client_auth_config(Vec::new())).unwrap();
    let default = TokenEndpointLimits::default();

    admit_sources(&configured, SOURCE, 40);
    admit_sources(&default, SOURCE, 40);
    assert_eq!(
        (
            configured.admit_source(SOURCE, at(NOW)),
            default.admit_source(SOURCE, at(NOW))
        ),
        (Err(FIFTY_MILLIS), Err(FIFTY_MILLIS))
    );
}

#[test]
fn the_refusal_names_every_key_it_refuses() {
    let refused = TokenEndpointLimits::from_config(&ClientAuthConfig {
        token_rate_per_second: 0,
        token_burst: 0,
        ..client_auth_config(Vec::new())
    })
    .expect_err("zero is refused");

    assert_eq!(
        refused.to_string(),
        "the token endpoint limits are refused: `auth.client.token_rate_per_second`: must be greater than zero; `auth.client.token_burst`: must be greater than zero"
    );
}

// ---- throttles that are told to an observer

fn observed() -> (
    TokenEndpointLimits,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let told = std::sync::Arc::clone(&seen);
    let limits =
        TokenEndpointLimits::default().observed_by(std::sync::Arc::new(move |throttled| {
            told.lock()
                .expect("the test's own record")
                .push(match throttled {
                    Throttled::Source => "source".to_owned(),
                    Throttled::Client(id) => format!("client {id}"),
                });
        }));
    (limits, seen)
}

fn told(seen: &std::sync::Mutex<Vec<String>>) -> Vec<String> {
    seen.lock().expect("the test's own record").clone()
}

#[test]
fn a_source_over_its_limit_is_told_as_a_source_once_for_each_refusal_and_never_for_an_admitted_request()
 {
    let (limits, seen) = observed();
    admit_sources(&limits, SOURCE, 40);
    assert_eq!(
        told(&seen),
        Vec::<String>::new(),
        "an admitted request is no throttle"
    );

    assert_eq!(limits.admit_source(SOURCE, at(NOW)), Err(FIFTY_MILLIS));
    assert_eq!(limits.admit_source(SOURCE, at(NOW)), Err(FIFTY_MILLIS));

    assert_eq!(told(&seen), ["source", "source"]);
}

#[test]
fn a_client_over_its_limit_is_told_by_its_id_and_another_client_is_not_throttled_by_it() {
    let (limits, seen) = observed();
    admit_clients(&limits, "legacy-batch", 40);

    assert_eq!(
        limits.admit_client("legacy-batch", at(NOW)),
        Err(FIFTY_MILLIS)
    );
    assert_eq!(limits.admit_client("other-batch", at(NOW)), Ok(()));

    assert_eq!(told(&seen), ["client legacy-batch"]);
}

#[test]
fn limits_with_no_observer_throttle_as_they_did() {
    let limits = TokenEndpointLimits::default();
    admit_sources(&limits, SOURCE, 40);

    assert_eq!(limits.admit_source(SOURCE, at(NOW)), Err(FIFTY_MILLIS));
}

#[test]
fn a_source_charged_by_the_control_port_is_limited_and_never_told_to_the_observer() {
    let (limits, seen) = observed();
    for _ in 0..40 {
        assert_eq!(limits.admit_control_source(SOURCE, at(NOW)), Ok(()));
    }

    assert_eq!(
        limits.admit_control_source(SOURCE, at(NOW)),
        Err(FIFTY_MILLIS)
    );

    assert_eq!(
        told(&seen),
        Vec::<String>::new(),
        "the control port has no token endpoint to throttle"
    );
}

#[test]
fn the_bucket_a_control_port_spent_is_the_one_the_token_endpoint_finds_spent_and_it_is_told_then() {
    let (limits, seen) = observed();
    for _ in 0..40 {
        assert_eq!(limits.admit_control_source(SOURCE, at(NOW)), Ok(()));
    }

    assert_eq!(limits.admit_source(SOURCE, at(NOW)), Err(FIFTY_MILLIS));

    assert_eq!(told(&seen), ["source"]);
}
