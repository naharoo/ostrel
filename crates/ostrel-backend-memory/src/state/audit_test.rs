use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{AuditEvent, AuditFilter, Cursor, Page};

use super::*;
use crate::state::test_support::ts;

fn event(id: &str, action: &str, at: i64) -> AuditEvent {
    AuditEvent {
        id: id.to_owned(),
        action: action.to_owned(),
        at_unix_us: at,
        ..AuditEvent::default()
    }
}

fn page(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn ids(paged: &Paged<AuditEvent>) -> Vec<&str> {
    paged.items.iter().map(|e| e.id.as_str()).collect()
}

fn state() -> AuditState {
    let mut state = AuditState::default();
    state.keep_for(Duration::from_micros(100));
    state
}

#[test]
fn an_event_is_kept_until_the_instant_its_retention_ends() {
    let mut state = state();
    state.append(event("a", "x", 1_000), ts(1_000)).unwrap();

    assert_eq!(
        ids(&state
            .list(&AuditFilter::default(), &page(10), ts(1_099))
            .unwrap()),
        vec!["a"]
    );
    assert_eq!(
        ids(&state
            .list(&AuditFilter::default(), &page(10), ts(1_100))
            .unwrap()),
        Vec::<&str>::new()
    );
}

#[test]
fn an_append_deletes_the_events_whose_retention_ended_and_a_sweep_finds_nothing() {
    let mut state = state();
    state.append(event("a", "x", 1_000), ts(1_000)).unwrap();
    state.append(event("b", "x", 1_200), ts(1_200)).unwrap();

    assert_eq!(state.sweep(ts(1_200), NonZeroU32::MIN), 0);
}

#[test]
fn a_sweep_deletes_the_oldest_expired_events_up_to_its_batch() {
    let mut state = state();
    for (id, at) in [("a", 1_000), ("b", 1_001), ("c", 1_002)] {
        state.append(event(id, "x", at), ts(1_002)).unwrap();
    }

    assert_eq!(state.sweep(ts(1_101), NonZeroU32::MIN), 1);
    assert_eq!(state.sweep(ts(1_101), NonZeroU32::new(10).unwrap()), 1);
    assert_eq!(state.sweep(ts(1_101), NonZeroU32::new(10).unwrap()), 0);
}

#[test]
fn an_event_appended_again_with_its_id_is_kept_again_after_the_first() {
    let mut state = state();
    state.append(event("a", "x", 1_000), ts(1_000)).unwrap();
    state.append(event("a", "y", 1_001), ts(1_001)).unwrap();

    assert_eq!(
        state
            .list(&AuditFilter::default(), &page(10), ts(1_001))
            .unwrap()
            .items,
        vec![event("a", "y", 1_001), event("a", "x", 1_000)]
    );
}

#[test]
fn an_event_dated_beyond_the_bound_past_now_is_refused_and_one_at_the_bound_is_kept() {
    let mut state = state();
    let bound = i64::try_from(AUDIT_FUTURE_BOUND.as_micros()).unwrap();

    state
        .append(event("a", "x", 1_000 + bound), ts(1_000))
        .unwrap();
    assert_eq!(
        state
            .append(event("b", "x", 1_001 + bound), ts(1_000))
            .unwrap_err(),
        AuditError::BeyondFutureBound {
            id: "b".to_owned(),
            at_unix_us: 1_001 + bound
        }
    );
}

#[test]
fn a_cursor_is_a_position_that_survives_the_deletion_of_its_event() {
    let mut state = state();
    for (id, at) in [("a", 1_000), ("b", 1_001), ("c", 1_002)] {
        state.append(event(id, "x", at), ts(1_002)).unwrap();
    }
    let first = state
        .list(&AuditFilter::default(), &page(1), ts(1_002))
        .unwrap();
    assert_eq!(state.sweep(ts(1_100), NonZeroU32::new(10).unwrap()), 1);

    let second = state
        .list(
            &AuditFilter::default(),
            &Page {
                after: first.next.clone(),
                limit: NonZeroU32::new(10).unwrap(),
            },
            ts(1_100),
        )
        .unwrap();

    assert_eq!(ids(&first), vec!["c"]);
    assert_eq!(ids(&second), vec!["b"]);
}

#[test]
fn a_cursor_without_the_prefix_or_the_number_is_foreign() {
    let state = state();
    for text in ["7", "audit:", "audit:x", "calls:7"] {
        let cursor = Cursor::try_from(text).unwrap();
        assert_eq!(
            state
                .list(
                    &AuditFilter::default(),
                    &Page {
                        after: Some(cursor.clone()),
                        limit: NonZeroU32::MIN,
                    },
                    ts(0),
                )
                .unwrap_err(),
            AuditError::ForeignCursor { cursor },
            "{text}"
        );
    }
}

#[test]
fn an_event_with_no_id_no_action_or_a_time_before_the_epoch_is_refused() {
    let mut state = state();

    assert_eq!(
        state.append(event("", "x", 1), ts(1)).unwrap_err(),
        AuditError::MissingId
    );
    assert_eq!(
        state.append(event("a", "", 1), ts(1)).unwrap_err(),
        AuditError::MissingAction { id: "a".to_owned() }
    );
    assert_eq!(
        state.append(event("a", "x", -1), ts(1)).unwrap_err(),
        AuditError::BeforeUnixEpoch {
            id: "a".to_owned(),
            at_unix_us: -1
        }
    );
}
