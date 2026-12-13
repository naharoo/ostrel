use axum::http::HeaderValue;

use super::*;

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.append(
            HeaderName::from_static(name),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    map
}

fn prefixes() -> Vec<String> {
    vec!["x-acme-".to_owned()]
}

fn read(pairs: &[(&'static str, &str)]) -> Result<CallHeaders, HeaderRefusal> {
    call_headers(&headers(pairs), &prefixes())
}

fn refusal(pairs: &[(&'static str, &str)]) -> String {
    read(pairs).unwrap_err().0
}

#[test]
fn a_request_with_none_of_the_headers_asks_for_nothing() {
    assert_eq!(read(&[]).unwrap(), CallHeaders::default());
}

#[test]
fn every_option_header_is_read_into_its_option() {
    let read = read(&[
        ("ostrel-timeout", "1h30m"),
        ("ostrel-wait-for-responder", "250ms"),
        ("ostrel-max-attempts", "3"),
        ("ostrel-target-group", "eu"),
        ("idempotency-key", "k-1"),
    ])
    .unwrap();

    assert_eq!(
        read.options,
        CallOptions {
            timeout: Some(prost_types::Duration {
                seconds: 5_400,
                nanos: 0
            }),
            wait_for_responder: Some(prost_types::Duration {
                seconds: 0,
                nanos: 250_000_000
            }),
            max_attempts: Some(3),
            target_group: Some("eu".to_owned()),
            idempotency_key: Some("k-1".to_owned()),
            initial_credits: 0,
            initial_credit_bytes: 0,
        }
    );
}

#[test]
fn a_duration_that_is_not_of_the_grammar_is_refused_by_the_header_that_carries_it() {
    for bad in ["30", "30 s", "-5s", "1.5s", "5x", "", "s", "1s1h"] {
        assert!(
            refusal(&[("ostrel-timeout", bad)]).starts_with("ostrel-timeout is not a duration: "),
            "{bad:?}"
        );
        assert!(
            refusal(&[("ostrel-wait-for-responder", bad)])
                .starts_with("ostrel-wait-for-responder is not a duration: "),
            "{bad:?}"
        );
    }
}

#[test]
fn a_zero_duration_is_read_as_zero_and_left_for_the_admission_to_judge() {
    let read = read(&[("ostrel-timeout", "0s")]).unwrap();

    assert_eq!(
        read.options.timeout,
        Some(prost_types::Duration {
            seconds: 0,
            nanos: 0
        })
    );
}

#[test]
fn max_attempts_is_a_whole_number_that_fits_and_zero_is_read_as_zero() {
    assert_eq!(
        read(&[("ostrel-max-attempts", "0")])
            .unwrap()
            .options
            .max_attempts,
        Some(0)
    );
    assert_eq!(
        read(&[("ostrel-max-attempts", "4294967295")])
            .unwrap()
            .options
            .max_attempts,
        Some(u32::MAX)
    );
    for bad in ["4294967296", "-1", "two", "1.5", ""] {
        assert_eq!(
            refusal(&[("ostrel-max-attempts", bad)]),
            "ostrel-max-attempts is not a whole number",
            "{bad:?}"
        );
    }
}

#[test]
fn an_empty_target_group_or_key_is_none() {
    let read = read(&[("ostrel-target-group", ""), ("idempotency-key", " ")]).unwrap();

    assert_eq!(read.options.target_group, None);
    assert_eq!(read.options.idempotency_key, None);
}

#[test]
fn a_header_sent_twice_is_refused_rather_than_read_as_its_first_value() {
    for name in [
        "ostrel-timeout",
        "ostrel-wait-for-responder",
        "ostrel-max-attempts",
        "ostrel-target-group",
        "idempotency-key",
        "traceparent",
    ] {
        assert_eq!(
            refusal(&[(name, "1s"), (name, "2s")]),
            format!("{name} is sent more than once")
        );
    }
}

#[test]
fn a_header_that_is_not_text_is_refused() {
    let mut map = HeaderMap::new();
    map.insert(
        HeaderName::from_static("ostrel-target-group"),
        HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap(),
    );

    assert_eq!(
        call_headers(&map, &prefixes()).unwrap_err().0,
        "ostrel-target-group is not text"
    );
}

#[test]
fn custom_metadata_is_the_headers_of_an_allowed_prefix_and_nothing_else() {
    let read = read(&[
        ("x-acme-region", "eu"),
        ("x-acme-tier", "gold"),
        ("x-other-thing", "ignored"),
        ("accept", "application/json"),
    ])
    .unwrap();

    assert_eq!(
        read.metadata,
        BTreeMap::from([
            ("x-acme-region".to_owned(), "eu".to_owned()),
            ("x-acme-tier".to_owned(), "gold".to_owned()),
        ])
    );
}

#[test]
fn a_repeated_custom_header_joins_its_values_and_a_value_that_is_not_text_is_refused() {
    let read = read(&[("x-acme-tag", "a"), ("x-acme-tag", "b")]).unwrap();
    assert_eq!(read.metadata["x-acme-tag"], "a, b");

    let mut map = HeaderMap::new();
    map.insert(
        HeaderName::from_static("x-acme-bin"),
        HeaderValue::from_bytes(&[0xff]).unwrap(),
    );
    assert_eq!(
        call_headers(&map, &prefixes()).unwrap_err().0,
        "x-acme-bin is not text"
    );
}

#[test]
fn no_prefix_means_no_metadata() {
    let read = call_headers(&headers(&[("x-acme-region", "eu")]), &[]).unwrap();

    assert_eq!(read.metadata, BTreeMap::new());
}

#[test]
fn a_header_that_starts_with_an_allowed_prefix_and_is_reserved_is_left_for_the_admission_to_refuse()
{
    let read = call_headers(
        &headers(&[("ostrel-timeout", "5s"), ("traceparent", "00-a-b-01")]),
        &["ostrel-".to_owned(), "trace".to_owned()],
    )
    .unwrap();

    assert_eq!(
        read.metadata,
        BTreeMap::from([
            ("ostrel-timeout".to_owned(), "5s".to_owned()),
            ("traceparent".to_owned(), "00-a-b-01".to_owned()),
        ])
    );
}

#[test]
fn the_trace_headers_are_the_trace_context() {
    let read = read(&[
        (
            "traceparent",
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        ),
        ("tracestate", "vendor=1"),
        ("baggage", "user=ann"),
    ])
    .unwrap();

    assert_eq!(
        read.trace,
        TraceContext {
            traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
            tracestate: "vendor=1".to_owned(),
            baggage: "user=ann".to_owned(),
        }
    );
}

#[test]
fn the_user_token_is_the_bearer_token_of_the_on_behalf_of_header() {
    assert_eq!(on_behalf_of(&headers(&[])), Ok(None));
    assert_eq!(
        on_behalf_of(&headers(&[("ostrel-on-behalf-of", "bearer abc.def.ghi")])),
        Ok(Some("abc.def.ghi".to_owned()))
    );
    for bad in ["abc", "Basic abc", "Bearer ", "Bearer"] {
        assert_eq!(
            on_behalf_of(&headers(&[("ostrel-on-behalf-of", bad)])),
            Err(HeaderRefusal(
                "Ostrel-On-Behalf-Of is not a bearer token".to_owned()
            )),
            "{bad:?}"
        );
    }
}
