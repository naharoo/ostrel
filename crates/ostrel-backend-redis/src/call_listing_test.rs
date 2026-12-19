use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::{CREATE, create, ts};

const FIRST: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const SECOND: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e02";

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn cursor(text: &str) -> Cursor {
    Cursor::try_from(text).unwrap()
}

fn page(after: Option<&str>, limit: u32) -> Page {
    Page {
        after: after.map(cursor),
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn listing(filter: CallFilter, limit: u32) -> CallListing {
    CallListing::new(filter, page(None, limit)).unwrap()
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

/// The arguments of a listing up to `wanted` calls after `after`, from `index`, of every call when `op`, client
/// tenant and `since` are absent, in any state when `states` is empty.
fn expected_args(
    after: &str,
    wanted: u64,
    index: &str,
    op: &str,
    client_tenant_since: [Option<&str>; 3],
    states: &[&str],
) -> ScriptArgs {
    let optional = |args: ScriptArgs, value: Option<&str>| match value {
        Some(value) => args.text("1").text(value),
        None => args.text("0").text(""),
    };
    let args = ScriptArgs::new()
        .text(after)
        .text(wanted)
        .text(index)
        .text(op);
    let [client_id, tenant, since] = client_tenant_since;
    let args = optional(optional(optional(args, client_id), tenant), since);
    args.list(states.iter())
}

#[test]
fn an_unfiltered_listing_reads_every_call_from_the_first_and_asks_for_one_more_than_its_page() {
    assert_eq!(
        listing(CallFilter::default(), 10).args(),
        expected_args("", 11, "all", "", [None, None, None], &[])
    );
}

#[test]
fn a_listing_filters_by_op_client_and_tenant_an_empty_tenant_included() {
    let filter = CallFilter {
        op: Some(create()),
        client_id: Some("client-a".to_owned()),
        tenant: Some(String::new()),
        state: None,
        since: None,
    };

    assert_eq!(
        listing(filter, 1).args(),
        expected_args(
            "",
            2,
            "all",
            CREATE,
            [Some("client-a"), Some(""), None],
            &[]
        )
    );
}

#[test]
fn a_listing_of_states_no_terminal_one_among_them_reads_only_the_active_calls() {
    let cases = [
        (
            StateFilter::NonTerminal,
            vec!["ADMITTED", "WAITING", "QUEUED", "RUNNING", "BACKOFF"],
        ),
        (StateFilter::Is(CallState::Queued), vec!["QUEUED"]),
    ];

    for (state, names) in cases {
        let filter = CallFilter {
            state: Some(state),
            ..CallFilter::default()
        };

        assert_eq!(
            listing(filter, 1).args(),
            expected_args("", 2, "active", "", [None, None, None], &names),
            "{state:?}"
        );
    }
}

#[test]
fn a_listing_of_the_waiting_calls_of_an_op_reads_the_waiting_index_of_that_op() {
    let filter = CallFilter {
        op: Some(create()),
        state: Some(StateFilter::Is(CallState::Waiting)),
        ..CallFilter::default()
    };

    assert_eq!(
        listing(filter, 100).args(),
        expected_args("", 101, "waiting", CREATE, [None, None, None], &["WAITING"])
    );
}

#[test]
fn a_listing_of_waiting_calls_that_names_no_op_or_more_states_reads_the_active_calls() {
    let cases = [
        CallFilter {
            state: Some(StateFilter::Is(CallState::Waiting)),
            ..CallFilter::default()
        },
        CallFilter {
            op: Some(create()),
            state: Some(StateFilter::NonTerminal),
            ..CallFilter::default()
        },
    ];

    for filter in cases {
        assert_eq!(
            listing(filter.clone(), 1).index(),
            CallIndex::Active,
            "{filter:?}"
        );
    }
}

#[test]
fn a_listing_of_completed_calls_reads_every_call() {
    let filter = CallFilter {
        state: Some(StateFilter::Is(CallState::Completed)),
        ..CallFilter::default()
    };

    assert_eq!(
        listing(filter, 1).args(),
        expected_args("", 2, "all", "", [None, None, None], &["COMPLETED"])
    );
}

#[test]
fn a_listing_resumes_after_the_call_id_its_cursor_names() {
    let listing = CallListing::new(CallFilter::default(), page(Some(FIRST), 3)).unwrap();

    assert_eq!(
        listing.args(),
        expected_args(FIRST, 4, "all", "", [None, None, None], &[])
    );
}

#[test]
fn a_cursor_that_is_no_call_id_is_invalid() {
    let error =
        CallListing::new(CallFilter::default(), page(Some("not-a-call-id"), 3)).unwrap_err();

    assert_eq!(
        error,
        ListCallsError::ForeignCursor {
            cursor: cursor("not-a-call-id")
        }
    );
    let BackendError::Invalid { detail } = BackendError::from(error) else {
        panic!("a foreign cursor is an invalid request");
    };
    assert_eq!(
        detail,
        "the calls listing did not hand out cursor not-a-call-id"
    );
}

fn row(call_id: &str, state: &str, outcome: Vec<Value>) -> Value {
    Value::Array(vec![
        text(call_id),
        text(CREATE),
        text(state),
        text("tenant-a"),
        text("scope-a"),
        text("client-a"),
        Value::Int(1_000),
        Value::Int(61_000_000),
        Value::Array(outcome),
    ])
}

fn summary(call_id: &str, state: CallState, outcome: Option<Outcome>) -> CallSummary {
    CallSummary {
        call_id: call_id.parse().unwrap(),
        op: create(),
        state,
        tenant: "tenant-a".to_owned(),
        scope: "scope-a".to_owned(),
        client_id: "client-a".to_owned(),
        admitted_at: ts(1_000),
        deadline: ts(61_000_000),
        outcome,
    }
}

#[test]
fn a_page_holds_the_summaries_of_the_listed_calls_with_their_final_outcomes() {
    let reply = Value::Array(vec![
        row(FIRST, "QUEUED", Vec::new()),
        row(
            SECOND,
            "COMPLETED",
            vec![text("CANCELLED"), text("NO"), Value::Int(0), text("")],
        ),
    ]);

    let paged = listing(CallFilter::default(), 2).page(reply).unwrap();

    assert_eq!(
        paged,
        Paged {
            items: vec![
                summary(FIRST, CallState::Queued, None),
                summary(
                    SECOND,
                    CallState::Completed,
                    Some(Outcome {
                        call_id: SECOND.to_owned(),
                        code: OutcomeCode::Cancelled.into(),
                        executed: Executed::No.into(),
                        ..Outcome::default()
                    })
                ),
            ],
            next: None,
        }
    );
}

#[test]
fn a_page_with_a_call_after_it_hands_out_its_last_call_id_as_the_cursor() {
    let reply = Value::Array(vec![
        row(FIRST, "ADMITTED", Vec::new()),
        row(SECOND, "ADMITTED", Vec::new()),
    ]);

    let paged = listing(CallFilter::default(), 1).page(reply).unwrap();

    assert_eq!(
        paged,
        Paged {
            items: vec![summary(FIRST, CallState::Admitted, None)],
            next: Some(cursor(FIRST)),
        }
    );
}

#[test]
fn a_listing_reply_the_adapter_does_not_know_is_unexpected() {
    let cases = [
        (Value::Int(1), "an array", "int(1)"),
        (
            Value::Array(vec![text(FIRST)]),
            "an array",
            "bulk-string(<38 bytes>)",
        ),
        (
            Value::Array(vec![row(FIRST, "PAUSED", Vec::new())]),
            "a call state",
            "\"PAUSED\"",
        ),
        (
            Value::Array(vec![row("c_x", "QUEUED", Vec::new())]),
            "a call id",
            "\"c_x\"",
        ),
    ];

    for (reply, expected, found) in cases {
        let error = listing(CallFilter::default(), 1).page(reply).unwrap_err();

        assert_eq!(
            internal(&error),
            &RedisBackendError::UnexpectedReply {
                script: "calls",
                expected,
                found: found.to_owned(),
            }
        );
    }
}

#[test]
fn a_listing_since_a_time_passes_it_in_microseconds() {
    let filter = CallFilter {
        since: Some(Ts::try_from(1_767_225_600_000_123).unwrap()),
        ..CallFilter::default()
    };

    assert_eq!(
        listing(filter, 1).args(),
        expected_args(
            "",
            2,
            "all",
            "",
            [None, None, Some("1767225600000123")],
            &[]
        )
    );
}
