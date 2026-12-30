//! The Calls page when a shard did not answer: what is shown is said not to be all there is.

use axum::http::StatusCode;
use ostrel_core::call_listing::{CallState, CallsShown, Cursor, ShardIndex};

use super::pages_test::{everything, page_as, paged};
use super::test_support::*;
use crate::admin_api::calls_test::summary;
use crate::admin_api::test_support::scripted_read;
use crate::admin_api::{AdminReads, ReadError};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";

fn missing(shards: &[u16]) -> AdminReads {
    let unanswered: Vec<ShardIndex> = shards.iter().copied().map(ShardIndex::new).collect();
    AdminReads {
        calls_shown: scripted_read(move || {
            let mut shown = paged(vec![summary(CALL, CallState::Running, None)]);
            shown.next = Some(Cursor::try_from(CALL).unwrap());
            Ok(CallsShown::Partial {
                shown,
                unanswered: unanswered.clone(),
            })
        })
        .0,
        ..everything()
    }
}

#[tokio::test]
async fn the_calls_page_shows_the_calls_found_and_says_the_list_is_incomplete() {
    let (_h, page) = page_as(missing(&[1]), viewer(), "/ui/calls").await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body
            .contains("This list is incomplete: shard 1 did not answer."),
        "{}",
        page.body
    );
    assert!(page.body.contains("callout-warn"), "{}", page.body);
    assert!(
        page.body.contains(CALL.split_at(10).0),
        "the calls found are shown"
    );
}

#[tokio::test]
async fn several_shards_are_named_together() {
    let (_h, page) = page_as(missing(&[1, 3]), viewer(), "/ui/calls").await;

    assert!(
        page.body
            .contains("This list is incomplete: shards 1 and 3 did not answer."),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn a_list_that_is_complete_says_nothing_of_the_kind() {
    let (_h, page) = page_as(everything(), viewer(), "/ui/calls").await;

    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains("incomplete"), "{}", page.body);
}

#[tokio::test]
async fn the_warning_stays_on_the_next_page_and_on_a_page_the_filter_restarted() {
    let (_h, next) = page_as(missing(&[1]), viewer(), &format!("/ui/calls?cursor={CALL}")).await;
    let (_h, filtered) = page_as(missing(&[1]), viewer(), "/ui/calls?state=RUNNING").await;

    for body in [&next.body, &filtered.body] {
        assert!(
            body.contains("This list is incomplete: shard 1 did not answer."),
            "{body}"
        );
    }
}

#[tokio::test]
async fn the_cancel_of_matching_calls_says_it_cannot_reach_the_calls_of_a_shard_that_did_not_answer()
 {
    let (_h, page) = page_as(missing(&[1]), operator(), "/ui/calls?state=RUNNING").await;

    let (_before, dialog) = page.body.split_once("id=\"dlg-bulk\"").unwrap();
    assert!(
        dialog.contains("shard 1 did not answer"),
        "the dialog does not take the list shown for every call: {dialog}"
    );
}

#[tokio::test]
async fn a_calls_read_that_fails_is_still_a_failed_read_and_not_an_incomplete_list() {
    let reads = AdminReads {
        calls_shown: scripted_read(|| {
            Err::<CallsShown, _>(ReadError::Unavailable(
                "the home shard did not answer".to_owned(),
            ))
        })
        .0,
        ..everything()
    };

    let (_h, page) = page_as(reads, viewer(), "/ui/calls").await;

    assert!(
        page.body.contains("the home shard did not answer"),
        "{}",
        page.body
    );
    assert!(
        !page.body.contains("This list is incomplete"),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn the_overview_says_its_calls_in_progress_are_incomplete_when_a_shard_did_not_answer() {
    let (_h, overview) = page_as(missing(&[1]), viewer(), "/ui/").await;

    assert!(
        overview
            .body
            .contains("This list is incomplete: shard 1 did not answer."),
        "{}",
        overview.body
    );
}

fn found_none(shards: &[u16]) -> AdminReads {
    let unanswered: Vec<ShardIndex> = shards.iter().copied().map(ShardIndex::new).collect();
    AdminReads {
        calls_shown: scripted_read(move || {
            Ok(CallsShown::Partial {
                shown: paged(Vec::new()),
                unanswered: unanswered.clone(),
            })
        })
        .0,
        ..everything()
    }
}

#[tokio::test]
async fn an_overview_that_found_no_call_says_where_it_looked_when_a_shard_did_not_answer() {
    let (_h, overview) = page_as(found_none(&[1]), viewer(), "/ui/").await;

    assert!(
        overview
            .body
            .contains("No call in progress on the shards that answered."),
        "{}",
        overview.body
    );
    assert!(
        !overview.body.contains("No call is in progress."),
        "{}",
        overview.body
    );
}

#[tokio::test]
async fn a_calls_page_that_found_no_call_says_where_it_looked_when_a_shard_did_not_answer() {
    let (_h, page) = page_as(found_none(&[1]), viewer(), "/ui/calls").await;

    assert!(
        page.body
            .contains("No call on the shards that answered matches the filter."),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn an_overview_that_found_no_call_with_every_shard_answering_says_no_call_is_in_progress() {
    let reads = AdminReads {
        calls_shown: scripted_read(|| Ok(CallsShown::Complete(paged(Vec::new())))).0,
        ..everything()
    };

    let (_h, overview) = page_as(reads, viewer(), "/ui/").await;

    assert!(
        overview.body.contains("No call is in progress."),
        "{}",
        overview.body
    );
}
