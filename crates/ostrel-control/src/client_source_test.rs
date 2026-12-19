//! Where a request to the control port comes from, and how many refused credentials a source may send.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use axum::extract::{ConnectInfo, Request};
use axum::http::header::HeaderName;
use ostrel_auth::client::{RateLimit, RateLimited, TokenEndpointLimits, TrustedProxies};
use ostrel_config::Cidr;

use super::*;

const FORWARDED: HeaderName = HeaderName::from_static("x-forwarded-for");

fn proxies(networks: &[&str]) -> TrustedProxies {
    TrustedProxies::new(
        networks
            .iter()
            .map(|network| network.parse::<Cidr>().unwrap())
            .collect(),
    )
}

fn request(peer: &str, forwarded: &[&str]) -> Request {
    let mut request = Request::builder().uri("/");
    for line in forwarded {
        request = request.header(FORWARDED, *line);
    }
    let mut request = request.body(axum::body::Body::empty()).unwrap();
    request.extensions_mut().insert(ConnectInfo(
        format!("{peer}:40000")
            .parse::<SocketAddr>()
            .unwrap_or_else(|_| format!("[{peer}]:40000").parse().unwrap()),
    ));
    request
}

struct Moved(Arc<AtomicU64>);

impl Moved {
    fn new() -> Self {
        Self(Arc::new(AtomicU64::new(1_800_000_000)))
    }

    fn clock(&self) -> WallClock {
        let seconds = Arc::clone(&self.0);
        Arc::new(move || {
            SystemTime::UNIX_EPOCH + Duration::from_secs(seconds.load(Ordering::SeqCst))
        })
    }

    fn advance(&self, by: Duration) {
        self.0.fetch_add(by.as_secs(), Ordering::SeqCst);
    }
}

fn limited(
    burst: u32,
    proxies: TrustedProxies,
    clock: &Moved,
) -> (ClientSource, Arc<TokenEndpointLimits>) {
    let limits = Arc::new(TokenEndpointLimits::new(
        RateLimit::new(NonZeroU32::new(1).unwrap(), NonZeroU32::new(burst).unwrap()).unwrap(),
    ));
    (
        ClientSource::new(proxies, Arc::clone(&limits), clock.clock()),
        limits,
    )
}

fn source_of(source: &ClientSource, request: &Request) -> Option<String> {
    source.address(request).map(|address| address.to_string())
}

#[test]
fn with_no_proxy_trusted_the_source_is_the_peer_whatever_the_header_says() {
    let (source, _limits) = limited(2, proxies(&[]), &Moved::new());

    assert_eq!(
        source_of(&source, &request("10.0.0.1", &["203.0.113.9"])).as_deref(),
        Some("10.0.0.1")
    );
}

#[test]
fn behind_a_trusted_proxy_the_source_is_the_client_it_names() {
    let (source, _limits) = limited(2, proxies(&["10.0.0.0/8"]), &Moved::new());

    assert_eq!(
        source_of(&source, &request("10.0.0.1", &["203.0.113.9"])).as_deref(),
        Some("203.0.113.9")
    );
}

#[test]
fn the_source_is_the_right_most_hop_that_is_not_a_trusted_proxy() {
    let (source, _limits) = limited(2, proxies(&["10.0.0.0/8"]), &Moved::new());

    assert_eq!(
        source_of(
            &source,
            &request("10.0.0.1", &["198.51.100.7, 203.0.113.9, 10.0.0.5"])
        )
        .as_deref(),
        Some("203.0.113.9"),
        "what a client wrote to the left of the hop a proxy added is not believed"
    );
}

#[test]
fn a_header_from_a_peer_that_is_not_a_trusted_proxy_is_not_believed() {
    let (source, _limits) = limited(2, proxies(&["10.0.0.0/8"]), &Moved::new());

    assert_eq!(
        source_of(&source, &request("192.0.2.4", &["203.0.113.9"])).as_deref(),
        Some("192.0.2.4")
    );
}

#[test]
fn a_header_that_is_not_a_list_of_addresses_counts_as_absent() {
    let (source, _limits) = limited(2, proxies(&["10.0.0.0/8"]), &Moved::new());

    for malformed in [
        "not-an-address",
        "203.0.113.9:8080",
        "203.0.113.9,",
        "198.51.100.1, ",
    ] {
        assert_eq!(
            source_of(&source, &request("10.0.0.1", &[malformed])).as_deref(),
            Some("10.0.0.1"),
            "{malformed}"
        );
    }
}

#[test]
fn what_a_client_wrote_that_is_not_an_address_to_the_left_of_the_first_untrusted_hop_is_never_read()
{
    let (source, _limits) = limited(2, proxies(&["10.0.0.0/8"]), &Moved::new());

    for forwarded in [
        "not-an-address, 203.0.113.9",
        "203.0.113.9:8080, 203.0.113.9",
        "203.0.113.9, , 203.0.113.9",
        "junk, 198.51.100.1, 203.0.113.9",
    ] {
        assert_eq!(
            source_of(&source, &request("10.0.0.1", &[forwarded])).as_deref(),
            Some("203.0.113.9"),
            "{forwarded}"
        );
    }
}

#[test]
fn a_hop_a_trusted_proxy_wrote_that_is_not_an_address_voids_the_header() {
    let (source, _limits) = limited(2, proxies(&["10.0.0.0/8"]), &Moved::new());

    assert_eq!(
        source_of(
            &source,
            &request("10.0.0.1", &["203.0.113.9, 10.0.0.7, junk"])
        )
        .as_deref(),
        Some("10.0.0.1")
    );
}

#[test]
fn the_lines_of_a_header_sent_twice_are_one_list() {
    let (source, _limits) = limited(2, proxies(&["10.0.0.0/8"]), &Moved::new());

    assert_eq!(
        source_of(
            &source,
            &request("10.0.0.1", &["198.51.100.7", "203.0.113.9"])
        )
        .as_deref(),
        Some("203.0.113.9")
    );
}

#[test]
fn a_peer_written_as_an_ipv4_mapped_ipv6_address_is_its_ipv4_address() {
    let (source, _limits) = limited(2, proxies(&["10.0.0.0/8"]), &Moved::new());

    assert_eq!(
        source_of(&source, &request("::ffff:10.0.0.1", &["203.0.113.9"])).as_deref(),
        Some("203.0.113.9")
    );
}

#[test]
fn a_request_with_no_peer_has_no_source() {
    let (source, _limits) = limited(2, proxies(&[]), &Moved::new());
    let bare = Request::builder()
        .uri("/")
        .body(axum::body::Body::empty())
        .unwrap();

    assert_eq!(source.address(&bare), None);
    assert_eq!(
        source.charge_refusal(&bare),
        Ok(()),
        "what has no source cannot be limited by one"
    );
}

#[test]
fn a_source_may_send_its_burst_of_refusals_and_is_limited_on_the_next() {
    let (source, _limits) = limited(2, proxies(&[]), &Moved::new());
    let from = || request("192.0.2.4", &[]);

    assert_eq!(source.charge_refusal(&from()), Ok(()));
    assert_eq!(source.charge_refusal(&from()), Ok(()));
    assert_eq!(
        source.charge_refusal(&from()),
        Err(RateLimited {
            retry_after: Duration::from_secs(1)
        })
    );
}

#[test]
fn the_limit_of_one_source_is_not_the_limit_of_another() {
    let (source, _limits) = limited(1, proxies(&[]), &Moved::new());

    assert_eq!(source.charge_refusal(&request("192.0.2.4", &[])), Ok(()));
    assert!(source.charge_refusal(&request("192.0.2.4", &[])).is_err());
    assert_eq!(source.charge_refusal(&request("192.0.2.5", &[])), Ok(()));
}

#[test]
fn behind_a_trusted_proxy_it_is_the_client_that_is_charged_and_not_the_proxy() {
    let (source, _limits) = limited(1, proxies(&["10.0.0.0/8"]), &Moved::new());

    assert_eq!(
        source.charge_refusal(&request("10.0.0.1", &["203.0.113.9"])),
        Ok(())
    );
    assert!(
        source
            .charge_refusal(&request("10.0.0.1", &["203.0.113.9"]))
            .is_err()
    );
    assert_eq!(
        source.charge_refusal(&request("10.0.0.1", &["203.0.113.10"])),
        Ok(())
    );
}

#[test]
fn the_limit_admits_one_refusal_more_for_each_second_that_passes() {
    let clock = Moved::new();
    let (source, _limits) = limited(1, proxies(&[]), &clock);
    let from = || request("192.0.2.4", &[]);
    assert_eq!(source.charge_refusal(&from()), Ok(()));
    assert!(source.charge_refusal(&from()).is_err());

    clock.advance(Duration::from_secs(1));

    assert_eq!(source.charge_refusal(&from()), Ok(()));
}

#[test]
fn the_refusals_spend_the_limits_of_the_token_endpoint_and_the_token_endpoint_spends_theirs() {
    let clock = Moved::new();
    let (source, limits) = limited(1, proxies(&[]), &clock);
    let peer: IpAddr = "192.0.2.4".parse().unwrap();

    assert_eq!(limits.admit_source(peer, clock.clock()()), Ok(()));

    assert!(
        source.charge_refusal(&request("192.0.2.4", &[])).is_err(),
        "a source that spent its limit at the token endpoint finds it spent on the control port"
    );
}

#[test]
fn a_refusal_the_control_port_limits_is_not_a_throttled_token_request_to_the_observer() {
    let clock = Moved::new();
    let told = Arc::new(std::sync::Mutex::new(0_usize));
    let counted = Arc::clone(&told);
    let limits = Arc::new(
        TokenEndpointLimits::new(
            RateLimit::new(NonZeroU32::new(1).unwrap(), NonZeroU32::new(1).unwrap()).unwrap(),
        )
        .observed_by(Arc::new(move |_throttled| {
            *counted.lock().unwrap() += 1;
        })),
    );
    let source = ClientSource::new(proxies(&[]), Arc::clone(&limits), clock.clock());
    assert_eq!(source.charge_refusal(&request("192.0.2.4", &[])), Ok(()));

    let refused = source.charge_refusal(&request("192.0.2.4", &[]));

    assert!(refused.is_err(), "the control port limits the source");
    assert_eq!(*told.lock().unwrap(), 0);
}
