use axum::http::header::{
    ACCESS_CONTROL_ALLOW_CREDENTIALS, ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS,
    ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_EXPOSE_HEADERS, ACCESS_CONTROL_MAX_AGE,
    ACCESS_CONTROL_REQUEST_HEADERS, ACCESS_CONTROL_REQUEST_METHOD, ORIGIN, VARY,
};
use ostrel_config::ConfigDuration;

use super::*;

const SITE: &str = "https://app.acme.com";

fn cors(origins: &[&str], max_age: Option<ConfigDuration>) -> Cors {
    Cors::new(
        &CorsConfig {
            allowed_origins: origins.iter().map(|origin| (*origin).to_owned()).collect(),
            max_age,
        },
        &["x-acme-".to_owned(), "x-trace-".to_owned()],
    )
}

fn request(pairs: &[(&axum::http::HeaderName, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.insert((*name).clone(), HeaderValue::from_str(value).unwrap());
    }
    map
}

fn preflight_request(origin: &str, asked: &str) -> HeaderMap {
    request(&[
        (&ORIGIN, origin),
        (&ACCESS_CONTROL_REQUEST_METHOD, "POST"),
        (&ACCESS_CONTROL_REQUEST_HEADERS, asked),
    ])
}

fn text(response: &Response, name: &axum::http::HeaderName) -> Option<String> {
    response
        .headers()
        .get(name)
        .map(|value| value.to_str().unwrap().to_owned())
}

#[test]
fn a_preflight_of_an_allowed_origin_is_answered_with_what_the_browser_may_send() {
    let rules = cors(&[SITE], Some(ConfigDuration::from_mins(10)));

    let response = rules
        .preflight(
            &Method::OPTIONS,
            &preflight_request(SITE, "authorization, content-type"),
        )
        .unwrap();

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        text(&response, &ACCESS_CONTROL_ALLOW_ORIGIN).as_deref(),
        Some(SITE)
    );
    assert_eq!(
        text(&response, &ACCESS_CONTROL_ALLOW_METHODS).as_deref(),
        Some("GET, POST, OPTIONS")
    );
    assert_eq!(
        text(&response, &ACCESS_CONTROL_ALLOW_HEADERS).as_deref(),
        Some("authorization, content-type")
    );
    assert_eq!(
        text(&response, &ACCESS_CONTROL_MAX_AGE).as_deref(),
        Some("600")
    );
}

#[test]
fn a_preflight_names_no_max_age_where_none_is_configured() {
    let response = cors(&[SITE], None)
        .preflight(&Method::OPTIONS, &preflight_request(SITE, "authorization"))
        .unwrap();

    assert_eq!(text(&response, &ACCESS_CONTROL_MAX_AGE), None);
}

#[test]
fn credentials_are_never_allowed() {
    let rules = cors(&[SITE, "*"], None);
    let preflight = rules
        .preflight(&Method::OPTIONS, &preflight_request(SITE, "authorization"))
        .unwrap();
    let mut answer = Response::new(Body::empty());
    rules.decorate(&request(&[(&ORIGIN, SITE)]), &mut answer);

    assert_eq!(text(&preflight, &ACCESS_CONTROL_ALLOW_CREDENTIALS), None);
    assert_eq!(text(&answer, &ACCESS_CONTROL_ALLOW_CREDENTIALS), None);
}

#[test]
fn the_headers_a_preflight_asks_for_are_echoed_only_where_the_request_may_carry_them() {
    let response = cors(&[SITE], None)
        .preflight(
            &Method::OPTIONS,
            &preflight_request(
                SITE,
                "Authorization, X-Acme-Region, x-trace-id, x-acme-region, cookie, x-other, ostrel-timeout, Idempotency-Key, Prefer",
            ),
        )
        .unwrap();

    assert_eq!(
        text(&response, &ACCESS_CONTROL_ALLOW_HEADERS).as_deref(),
        Some("authorization, x-acme-region, x-trace-id, ostrel-timeout, idempotency-key, prefer")
    );
}

#[test]
fn every_header_the_edge_reads_may_be_asked_for_in_a_preflight() {
    let every = [
        "authorization",
        "content-type",
        "accept",
        "idempotency-key",
        "ostrel-timeout",
        "ostrel-wait-for-responder",
        "ostrel-max-attempts",
        "ostrel-target-group",
        "ostrel-on-behalf-of",
        "prefer",
        "traceparent",
        "tracestate",
        "baggage",
    ]
    .join(", ");

    let response = cors(&[SITE], None)
        .preflight(&Method::OPTIONS, &preflight_request(SITE, &every))
        .unwrap();

    assert_eq!(text(&response, &ACCESS_CONTROL_ALLOW_HEADERS), Some(every));
}

#[test]
fn a_preflight_that_asks_for_no_header_the_request_may_carry_allows_none() {
    let response = cors(&[SITE], None)
        .preflight(
            &Method::OPTIONS,
            &preflight_request(SITE, "cookie, x-other"),
        )
        .unwrap();

    assert_eq!(text(&response, &ACCESS_CONTROL_ALLOW_HEADERS), None);
    assert_eq!(
        text(&response, &ACCESS_CONTROL_ALLOW_ORIGIN).as_deref(),
        Some(SITE)
    );
}

#[test]
fn a_preflight_of_an_origin_nobody_allowed_is_answered_with_no_permission() {
    let response = cors(&[SITE], Some(ConfigDuration::from_mins(10)))
        .preflight(
            &Method::OPTIONS,
            &preflight_request("https://evil.example", "authorization"),
        )
        .unwrap();

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    for name in [
        &ACCESS_CONTROL_ALLOW_ORIGIN,
        &ACCESS_CONTROL_ALLOW_METHODS,
        &ACCESS_CONTROL_ALLOW_HEADERS,
        &ACCESS_CONTROL_MAX_AGE,
    ] {
        assert_eq!(text(&response, name), None, "{name}");
    }
    assert_eq!(
        text(&response, &VARY).as_deref(),
        Some("Origin, Access-Control-Request-Headers")
    );
}

#[test]
fn an_origin_is_allowed_by_exact_match_only() {
    let rules = cors(&[SITE], None);
    for other in [
        "https://app.acme.com.evil.example",
        "http://app.acme.com",
        "https://APP.acme.com",
        "https://app.acme.com/",
        "null",
    ] {
        let response = rules
            .preflight(&Method::OPTIONS, &preflight_request(other, "authorization"))
            .unwrap();
        assert_eq!(
            text(&response, &ACCESS_CONTROL_ALLOW_ORIGIN),
            None,
            "{other}"
        );
    }
}

#[test]
fn a_listener_that_allows_every_origin_says_so_with_a_literal_star() {
    let rules = cors(&["*"], None);

    let response = rules
        .preflight(
            &Method::OPTIONS,
            &preflight_request("https://anywhere.example", "authorization"),
        )
        .unwrap();

    assert_eq!(
        text(&response, &ACCESS_CONTROL_ALLOW_ORIGIN).as_deref(),
        Some("*")
    );
}

#[test]
fn a_request_that_is_not_a_preflight_is_not_answered_as_one() {
    let rules = cors(&[SITE], None);

    assert!(
        rules
            .preflight(&Method::OPTIONS, &request(&[(&ORIGIN, SITE)]))
            .is_none()
    );
    assert!(
        rules
            .preflight(
                &Method::OPTIONS,
                &request(&[(&ACCESS_CONTROL_REQUEST_METHOD, "POST")])
            )
            .is_none()
    );
    assert!(
        rules
            .preflight(&Method::POST, &preflight_request(SITE, "authorization"))
            .is_none()
    );
    assert!(
        rules
            .preflight(&Method::GET, &preflight_request(SITE, "authorization"))
            .is_none()
    );
}

#[test]
fn a_response_to_an_allowed_origin_exposes_the_headers_of_the_call_and_the_location() {
    let rules = cors(&[SITE], None);
    let mut response = Response::new(Body::empty());

    rules.decorate(&request(&[(&ORIGIN, SITE)]), &mut response);

    assert_eq!(
        text(&response, &ACCESS_CONTROL_ALLOW_ORIGIN).as_deref(),
        Some(SITE)
    );
    assert_eq!(
        text(&response, &ACCESS_CONTROL_EXPOSE_HEADERS).as_deref(),
        Some(
            "Ostrel-Call-Id, Ostrel-Outcome, Ostrel-Attempts, Location, Retry-After, RateLimit, RateLimit-Policy, Deprecation, Preference-Applied"
        )
    );
    assert_eq!(text(&response, &VARY).as_deref(), Some("Origin"));
}

#[test]
fn every_response_varies_by_origin_and_one_to_another_origin_or_none_allows_nothing() {
    let rules = cors(&[SITE], None);
    for headers in [
        request(&[(&ORIGIN, "https://evil.example")]),
        HeaderMap::new(),
    ] {
        let mut response = Response::new(Body::empty());

        rules.decorate(&headers, &mut response);

        assert_eq!(text(&response, &VARY).as_deref(), Some("Origin"));
        assert_eq!(text(&response, &ACCESS_CONTROL_ALLOW_ORIGIN), None);
        assert_eq!(text(&response, &ACCESS_CONTROL_EXPOSE_HEADERS), None);
    }
}

#[test]
fn a_vary_a_response_already_has_is_kept() {
    let mut response = Response::new(Body::empty());
    response
        .headers_mut()
        .insert(VARY, HeaderValue::from_static("Accept"));

    cors(&[SITE], None).decorate(&request(&[(&ORIGIN, SITE)]), &mut response);

    let varies: Vec<_> = response.headers().get_all(VARY).iter().collect();
    assert_eq!(varies, ["Accept", "Origin"]);
}

#[test]
fn a_prefix_allows_only_the_headers_that_start_with_it() {
    let response = cors(&[SITE], None)
        .preflight(
            &Method::OPTIONS,
            &preflight_request(SITE, "not-x-acme-region, x-acme, x-acme-region"),
        )
        .unwrap();

    assert_eq!(
        text(&response, &ACCESS_CONTROL_ALLOW_HEADERS).as_deref(),
        Some("x-acme-region")
    );
}
