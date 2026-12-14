use axum::http::Uri;

use super::*;

fn uri(query: &str) -> Uri {
    format!("/api/v1/audit{query}").parse().unwrap()
}

fn parse(query: &str, allowed: &[&'static str]) -> Result<Query, QueryError> {
    Query::parse(&uri(query), allowed)
}

fn page(query: &str) -> Result<Page, QueryError> {
    parse(query, &[]).and_then(|query| query.page())
}

#[test]
fn a_request_without_a_query_asks_for_the_first_fifty() {
    assert_eq!(
        page("").unwrap(),
        Page {
            after: None,
            limit: NonZeroU32::new(50).unwrap()
        }
    );
}

#[test]
fn the_limit_is_read_between_one_and_five_hundred() {
    assert_eq!(page("?limit=1").unwrap().limit.get(), 1);
    assert_eq!(page("?limit=500").unwrap().limit.get(), 500);
}

#[test]
fn a_limit_outside_one_to_five_hundred_or_not_a_number_is_refused_with_the_rule() {
    for limit in ["0", "501", "-1", "abc", "1.5", "4294967297", "+3x"] {
        assert_eq!(
            page(&format!("?limit={limit}")).unwrap_err(),
            QueryError::InvalidLimit,
            "limit {limit}"
        );
    }
    assert_eq!(
        QueryError::InvalidLimit.to_string(),
        "the `limit` must be a whole number from 1 to 500"
    );
}

#[test]
fn a_cursor_is_passed_on_untouched() {
    assert_eq!(
        page("?cursor=1767225600-3").unwrap().after,
        Some(Cursor::try_from("1767225600-3").unwrap())
    );
}

#[test]
fn an_empty_cursor_is_refused() {
    assert_eq!(page("?cursor=").unwrap_err(), QueryError::Empty("cursor"));
    assert_eq!(
        QueryError::Empty("cursor").to_string(),
        "the query's `cursor` is empty"
    );
}

#[test]
fn a_parameter_the_route_does_not_take_is_refused_by_name() {
    let refused = parse("?op=a.b", &[]).unwrap_err();

    assert_eq!(refused, QueryError::Unknown("op".to_owned()));
    assert_eq!(
        refused.to_string(),
        "the query has an unknown parameter `op`"
    );
}

#[test]
fn a_parameter_named_twice_is_refused() {
    let refused = parse("?action=a&action=b", &["action"]).unwrap_err();

    assert_eq!(refused, QueryError::Repeated("action".to_owned()));
    assert_eq!(refused.to_string(), "the query names `action` twice");
}

#[test]
fn a_filter_is_read_decoded_and_an_absent_one_is_none() {
    let query = parse(
        "?action=contract.pushed&target=a%20b",
        &["action", "target", "tenant"],
    )
    .unwrap();

    assert_eq!(query.filter("action").unwrap(), Some("contract.pushed"));
    assert_eq!(query.filter("target").unwrap(), Some("a b"));
    assert_eq!(query.filter("tenant").unwrap(), None);
}

#[test]
fn an_empty_filter_is_refused() {
    let query = parse("?action=", &["action"]).unwrap();

    assert_eq!(
        query.filter("action").unwrap_err(),
        QueryError::Empty("action")
    );
}

#[test]
fn since_is_microseconds_since_the_unix_epoch() {
    let query = parse("?since=1767225600000000", &["since"]).unwrap();

    assert_eq!(
        query.since().unwrap(),
        Some(Ts::try_from(1_767_225_600_000_000).unwrap())
    );
    assert_eq!(parse("", &["since"]).unwrap().since().unwrap(), None);
}

#[test]
fn a_since_that_is_not_such_a_time_is_refused_with_the_rule() {
    for since in ["yesterday", "-5", "1.5", "99999999999999999999"] {
        let query = parse(&format!("?since={since}"), &["since"]).unwrap();
        assert_eq!(
            query.since().unwrap_err(),
            QueryError::InvalidSince,
            "{since}"
        );
    }
    assert_eq!(
        QueryError::InvalidSince.to_string(),
        "the `since` must be microseconds since the Unix epoch"
    );
}

#[test]
fn a_required_parameter_the_query_does_not_name_is_missing_and_an_empty_one_is_empty() {
    let query = parse("?scope=", &["op", "scope"]).unwrap();

    assert_eq!(query.required("op"), Err(QueryError::Missing("op")));
    assert_eq!(query.required("scope"), Err(QueryError::Empty("scope")));
    assert_eq!(
        parse("?op=x", &["op"]).unwrap().required("op"),
        Ok("x")
    );
}

#[test]
fn a_read_of_one_thing_refuses_a_cursor_and_a_limit() {
    assert_eq!(
        parse("?cursor=a", &[]).unwrap().refuse_paging(),
        Err(QueryError::Unknown("cursor".to_owned()))
    );
    assert_eq!(
        parse("?limit=3", &[]).unwrap().refuse_paging(),
        Err(QueryError::Unknown("limit".to_owned()))
    );
    assert_eq!(parse("", &[]).unwrap().refuse_paging(), Ok(()));
}
