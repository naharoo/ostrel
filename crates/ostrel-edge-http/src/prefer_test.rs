use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue, header::HeaderName};

use super::*;

const PREFER: HeaderName = HeaderName::from_static("prefer");

fn headers(lines: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for line in lines {
        headers.append(PREFER, HeaderValue::from_str(line).expect("a header value"));
    }
    headers
}

#[test]
fn no_prefer_header_prefers_nothing() {
    assert_eq!(Prefer::of(&HeaderMap::new()), Prefer::default());
}

#[test]
fn respond_async_is_read_among_other_preferences_whatever_its_case() {
    let prefer = Prefer::of(&headers(&["return=minimal, Respond-Async"]));

    assert!(prefer.respond_async);
    assert_eq!(prefer.wait, None);
}

#[test]
fn respond_async_with_a_value_is_not_the_preference() {
    assert!(!Prefer::of(&headers(&["respond-async=1"])).respond_async);
}

#[test]
fn wait_is_a_whole_number_of_seconds() {
    assert_eq!(
        Prefer::of(&headers(&["wait=30"])).wait,
        Some(Duration::from_secs(30))
    );
}

#[test]
fn wait_of_zero_is_a_wait_of_nothing() {
    assert_eq!(Prefer::of(&headers(&["wait=0"])).wait, Some(Duration::ZERO));
}

#[test]
fn wait_is_capped_at_sixty_seconds_and_sixty_is_not_capped() {
    assert_eq!(
        Prefer::of(&headers(&["wait=60"])).wait,
        Some(Duration::from_secs(60))
    );
    assert_eq!(
        Prefer::of(&headers(&["wait=61"])).wait,
        Some(Duration::from_secs(60))
    );
    assert_eq!(
        Prefer::of(&headers(&["wait=18446744073709551615"])).wait,
        Some(Duration::from_secs(60))
    );
}

#[test]
fn a_wait_that_is_not_a_whole_number_is_ignored() {
    for value in [
        "wait=",
        "wait=abc",
        "wait=-1",
        "wait=1.5",
        "wait=\"5\"x",
        "wait",
    ] {
        assert_eq!(Prefer::of(&headers(&[value])).wait, None, "{value}");
    }
}

#[test]
fn a_quoted_wait_is_read_and_parameters_after_it_are_ignored() {
    assert_eq!(
        Prefer::of(&headers(&["wait=\"5\"; foo=bar"])).wait,
        Some(Duration::from_secs(5))
    );
}

#[test]
fn preferences_on_separate_lines_are_read_as_one_list() {
    let prefer = Prefer::of(&headers(&["respond-async", "wait=7"]));

    assert!(prefer.respond_async);
    assert_eq!(prefer.wait, Some(Duration::from_secs(7)));
}

#[test]
fn the_first_wait_of_the_list_is_the_one_that_applies() {
    assert_eq!(
        Prefer::of(&headers(&["wait=3, wait=9"])).wait,
        Some(Duration::from_secs(3))
    );
}

#[test]
fn the_applied_preference_names_what_was_honoured_with_the_wait_as_capped() {
    assert_eq!(applied_respond_async(), "respond-async");
    assert_eq!(applied_wait(Duration::from_secs(60)), "wait=60");
}
