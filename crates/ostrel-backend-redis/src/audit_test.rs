use std::num::NonZeroU32;
use std::time::Duration;

use super::*;
use crate::error::RedisBackendError;
use ostrel_backend::types::{AuditEvent, AuditFilter, Cursor, Page};
use ostrel_gateway_proto::identifiers::Ts;

const RETENTION: Duration = Duration::from_secs(3_600);

fn event(id: &str, action: &str, at: i64) -> AuditEvent {
    AuditEvent {
        id: id.to_owned(),
        action: action.to_owned(),
        at_unix_us: at,
        ..AuditEvent::default()
    }
}

fn page(after: Option<&str>, limit: u32) -> Page {
    Page {
        after: after.map(|text| Cursor::try_from(text).unwrap()),
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn reply(examined_up_to: &str, rows: Vec<Value>) -> Value {
    let mut values = vec![Value::BulkString(examined_up_to.as_bytes().to_vec())];
    values.extend(rows);
    Value::Array(values)
}

fn row(stream_id: &str, event: &AuditEvent) -> Value {
    Value::Array(vec![
        Value::BulkString(stream_id.as_bytes().to_vec()),
        Value::BulkString(event.encode_to_vec()),
    ])
}

#[test]
fn an_append_sends_the_time_the_action_the_retention_the_bound_the_budget_and_the_encoding() {
    let e = event("a1", "contract.pushed", 1_500);

    let appending = AuditAppending::new(&e, RETENTION).unwrap();

    assert_eq!(
        appending.args(),
        &ScriptArgs::new()
            .text(1_500)
            .text("contract.pushed")
            .text(3_600_000_000_u64)
            .text(60_000_000_u64)
            .text(100)
            .bytes(&e.encode_to_vec())
    );
}

#[test]
fn an_event_with_no_id_no_action_or_a_time_before_the_epoch_is_refused() {
    assert_eq!(
        AuditAppending::new(&event("", "x", 1), RETENTION).unwrap_err(),
        AuditError::MissingId
    );
    assert_eq!(
        AuditAppending::new(&event("a", "", 1), RETENTION).unwrap_err(),
        AuditError::MissingAction { id: "a".to_owned() }
    );
    assert_eq!(
        AuditAppending::new(&event("a", "x", -1), RETENTION).unwrap_err(),
        AuditError::BeforeUnixEpoch {
            id: "a".to_owned(),
            at_unix_us: -1
        }
    );
}

#[test]
fn a_listing_asks_one_item_more_than_the_page_and_sends_what_it_matches() {
    let filter = AuditFilter {
        action: Some("control.denied".to_owned()),
        since: Some(Ts::try_from(42).unwrap()),
    };

    let listing = AuditListing::new(&filter, &page(Some("17-3"), 5), RETENTION).unwrap();

    assert_eq!(
        listing.args(),
        &ScriptArgs::new()
            .text("17-3")
            .text(6)
            .text("control.denied")
            .text(42)
            .text(3_600_000_000_u64)
            .text(100)
            .text(60_000_000_u64)
    );
}

#[test]
fn a_listing_that_matches_everything_sends_empty_and_negative_filters() {
    let listing = AuditListing::new(&AuditFilter::default(), &page(None, 1), RETENTION).unwrap();

    assert_eq!(
        listing.args(),
        &ScriptArgs::new()
            .text("")
            .text(2)
            .text("")
            .text(-1)
            .text(3_600_000_000_u64)
            .text(100)
            .text(60_000_000_u64)
    );
}

#[test]
fn only_a_stream_id_is_a_cursor() {
    for text in [
        "not-an-audit-cursor",
        "17",
        "17-",
        "-3",
        "a-b",
        "17-3-1",
        "audit:3",
    ] {
        let cursor = Cursor::try_from(text).unwrap();
        assert_eq!(
            AuditListing::new(&AuditFilter::default(), &page(Some(text), 1), RETENTION)
                .unwrap_err(),
            AuditError::ForeignCursor { cursor },
            "{text}"
        );
    }
}

#[test]
fn a_page_with_one_row_more_than_its_limit_has_a_next_cursor_at_its_last_item() {
    let listing = AuditListing::new(&AuditFilter::default(), &page(None, 2), RETENTION).unwrap();
    let rows = reply(
        "",
        vec![
            row("30-0", &event("c", "x", 3)),
            row("20-0", &event("b", "x", 2)),
            row("10-0", &event("a", "x", 1)),
        ],
    );

    let paged = listing.page(rows).unwrap();

    assert_eq!(
        paged,
        Paged {
            items: vec![event("c", "x", 3), event("b", "x", 2)],
            next: Some(Cursor::try_from("20-0").unwrap()),
        }
    );
}

#[test]
fn a_page_with_no_more_rows_than_its_limit_has_no_next_cursor() {
    let listing = AuditListing::new(&AuditFilter::default(), &page(None, 2), RETENTION).unwrap();
    let rows = reply(
        "",
        vec![
            row("20-0", &event("b", "x", 2)),
            row("10-0", &event("a", "x", 1)),
        ],
    );

    assert_eq!(listing.page(rows).unwrap().next, None);
}

#[test]
fn a_page_whose_call_examined_its_budget_has_a_next_cursor_where_it_stopped_even_with_no_items() {
    let listing = AuditListing::new(&AuditFilter::default(), &page(None, 2), RETENTION).unwrap();

    assert_eq!(
        listing.page(reply("7-2", Vec::new())).unwrap(),
        Paged {
            items: Vec::new(),
            next: Some(Cursor::try_from("7-2").unwrap()),
        }
    );
    assert_eq!(
        listing
            .page(reply("7-2", vec![row("9-0", &event("a", "x", 1))]))
            .unwrap(),
        Paged {
            items: vec![event("a", "x", 1)],
            next: Some(Cursor::try_from("7-2").unwrap()),
        }
    );
}

#[test]
fn a_row_that_is_no_encoded_event_is_an_unexpected_reply_that_shows_no_content() {
    let listing = AuditListing::new(&AuditFilter::default(), &page(None, 2), RETENTION).unwrap();
    let rows = reply(
        "",
        vec![Value::Array(vec![
            Value::BulkString(b"10-0".to_vec()),
            Value::BulkString(vec![0xff, 0xff, 0xff]),
        ])],
    );

    let error = listing.page(rows).unwrap_err();

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<RedisBackendError>(),
        Some(&RedisBackendError::UnexpectedReply {
            script: "audit",
            expected: "an encoded audit event",
            found: "bulk-string(<3 bytes>)".to_owned(),
        })
    );
}

#[test]
fn an_append_replies_ok_or_that_its_time_is_beyond_the_bound_and_nothing_else() {
    let appending = AuditAppending::new(&event("a1", "x", 1), RETENTION).unwrap();
    let tagged = |tag: &str| Value::Array(vec![Value::BulkString(tag.as_bytes().to_vec())]);

    appending.outcome(tagged("ok")).unwrap();
    let BackendError::Invalid { detail } = appending.outcome(tagged("beyond_bound")).unwrap_err()
    else {
        panic!("expected an invalid event");
    };
    assert_eq!(
        detail,
        "audit event a1 is dated beyond the bound past the Backend's time"
    );
    assert!(appending.outcome(tagged("nope")).is_err());
}
