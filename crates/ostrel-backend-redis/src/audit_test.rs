use std::num::NonZeroU32;
use std::time::Duration;

use super::*;
use crate::error::RedisBackendError;
use ostrel_backend::types::{AuditEvent, AuditFilter, Cursor, Page};
use ostrel_proto::identifiers::Ts;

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

fn row(stream_id: &str, event: &AuditEvent) -> Value {
    Value::Array(vec![
        Value::BulkString(stream_id.as_bytes().to_vec()),
        Value::BulkString(event.encode_to_vec()),
    ])
}

#[test]
fn an_append_sends_the_id_the_time_the_action_the_retention_and_the_encoding() {
    let e = event("a1", "contract.pushed", 1_500);

    let appending = AuditAppending::new(&e, RETENTION).unwrap();

    assert_eq!(
        appending.args(),
        &ScriptArgs::new()
            .text("a1")
            .text(1_500)
            .text("contract.pushed")
            .text(3_600_000_000_u64)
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
    let rows = Value::Array(vec![
        row("30-0", &event("c", "x", 3)),
        row("20-0", &event("b", "x", 2)),
        row("10-0", &event("a", "x", 1)),
    ]);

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
    let rows = Value::Array(vec![
        row("20-0", &event("b", "x", 2)),
        row("10-0", &event("a", "x", 1)),
    ]);

    assert_eq!(listing.page(rows).unwrap().next, None);
}

#[test]
fn a_row_that_is_no_encoded_event_is_an_unexpected_reply_that_shows_no_content() {
    let listing = AuditListing::new(&AuditFilter::default(), &page(None, 2), RETENTION).unwrap();
    let rows = Value::Array(vec![Value::Array(vec![
        Value::BulkString(b"10-0".to_vec()),
        Value::BulkString(vec![0xff, 0xff, 0xff]),
    ])]);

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
fn an_append_replies_ok_and_nothing_else() {
    assert!(AuditAppending::outcome(Value::Array(vec![Value::BulkString(b"ok".to_vec())])).is_ok());
    assert!(
        AuditAppending::outcome(Value::Array(vec![Value::BulkString(b"nope".to_vec())])).is_err()
    );
}
