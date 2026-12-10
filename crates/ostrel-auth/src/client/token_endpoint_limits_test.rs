use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::num::NonZeroU32;
use std::time::Duration;

use super::*;
use ostrel_config::ClientAuthConfig;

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
    let limits = TokenEndpointLimits::new(RateLimit::new(
        NonZeroU32::new(1).unwrap(),
        NonZeroU32::new(1).unwrap(),
    ));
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
    });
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
