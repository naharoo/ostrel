//! The read pages: each is made from the answers of the Admin API's routes, asked in process, and shows what its
//! reference page shows with the current values of this cluster.

use std::collections::BTreeMap;

use axum::http::StatusCode;
use ostrel_core::audit::{AuditRecord, Page, Paged};
use ostrel_core::call_listing::{
    CallFilter, CallState, CallSummary, CallsShown, CollectRule, Cursor,
};
use ostrel_core::live_counts::{ClusterCounts, LiveCounts, QueueGroup};
use ostrel_core::stream_view::{ChannelView, StreamView};
use ostrel_gateway_proto::identifiers::{Branch, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::Ts;

use super::test_support::*;
use crate::admin_api::test_support::{scripted_read, unreachable_writes};
use crate::admin_api::{AdminReads, ReadError};
use crate::admin_api::{
    call_detail_test, calls_test, clients_test, config::config_test, contracts_test, dedup_test,
    diff_test, listeners_test, nodes_test, ops_test, registrations_test, revisions_test,
};

pub(super) const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
pub(super) const CREATE: &str = "acme.orders.v1.Orders/Create";

fn op(text: &str) -> OpId {
    text.parse().unwrap()
}

pub(super) fn paged<T>(items: Vec<T>) -> Paged<T> {
    Paged { items, next: None }
}

fn live() -> LiveCounts {
    LiveCounts {
        sampled_at: Ts::try_from(1_800_000_000_000_000).unwrap(),
        counts: ClusterCounts {
            calls_in_flight: BTreeMap::from([(op(CREATE), 214)]),
            queue_depth: BTreeMap::from([
                ((op(CREATE), QueueGroup::Group("blue".parse().unwrap())), 37),
                ((op(CREATE), QueueGroup::Unassigned), 5),
            ]),
            registrations: BTreeMap::from([((op(CREATE), "blue".parse().unwrap()), 3)]),
            free_credits: BTreeMap::from([((op(CREATE), "blue".parse().unwrap()), 0)]),
        },
    }
}

/// A finished unary call: the fixture of the Admin API's tests is a Broadcast's, and this is not.
pub(super) fn unary() -> ostrel_core::call_listing::CallRecord {
    let mut record = call_detail_test::record();
    record.collect = None;
    record
}

pub(super) fn audit_record() -> AuditRecord {
    AuditRecord {
        id: "0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01".to_owned(),
        at_unix_us: 1_800_000_000_000_000,
        surface: "ui".to_owned(),
        subject: "ann".to_owned(),
        client_id: String::new(),
        ip: "10.0.0.1".to_owned(),
        action: "call.cancelled".to_owned(),
        target: CALL.to_owned(),
        details: vec![(
            "reason".to_owned(),
            "the orders contract is being replaced".to_owned(),
        )],
        outcome: "accepted".to_owned(),
        trace_id: String::new(),
    }
}

/// Every read of the Admin API answering with a fixture.
pub(super) fn everything() -> AdminReads {
    let summary = calls_test::summary(CALL, CallState::Running, None);
    AdminReads {
        counts: scripted_read(|| Ok(live())).0,
        calls: scripted_read({
            let summary = summary.clone();
            move || Ok(paged(vec![summary.clone()]))
        })
        .0,
        calls_shown: scripted_read(move || {
            Ok(CallsShown::Complete(paged(vec![summary.clone()])))
        })
        .0,
        call: scripted_read(|| Ok(Some(unary()))).0,
        ops: scripted_read(|| {
            let mut invalid = ops_test::view("acme.orders.v1.Orders/Ship");
            invalid.invalid_reasons = vec!["the timeout is longer than the contract allows".to_owned()];
            Ok(paged(vec![ops_test::view(CREATE), invalid]))
        })
        .0,
        op: scripted_read(|| Ok(Some(ops_test::view(CREATE)))).0,
        registrations: scripted_read(|| Ok(paged(vec![registrations_test::info()]))).0,
        nodes: scripted_read(|| Ok(nodes_test::listed(vec![nodes_test::node()]))).0,
        listeners: scripted_read(|| Ok(paged(listeners_test::configured()))).0,
        clients: scripted_read(|| Ok(paged(vec![clients_test::summary()]))).0,
        dedup: scripted_read(|| {
            Ok(Some(dedup_test::record(
                ostrel_core::call_listing::DedupRecordState::Completed { cached: true },
                Some(1_800_000_600_000_000),
            )))
        })
        .0,
        contracts: scripted_read(|| Ok(paged(vec![contracts_test::view()]))).0,
        contract: scripted_read(|| {
            let mut view = contracts_test::view();
            view.proto = Some("syntax = \"proto3\";\n\npackage acme.orders.v1;\n".to_owned());
            Ok(Some(view))
        })
        .0,
        revisions: scripted_read(|| {
            Ok(Some(paged(vec![
                revisions_test::meta(1, false),
                revisions_test::meta(2, true),
            ])))
        })
        .0,
        revision: scripted_read(|| Ok(Some(revisions_test::view()))).0,
        diff: scripted_read(|| Ok(Some(diff_test::diff_of(2, 1)))).0,
        config: scripted_read(|| {
            Ok(config_test::canonical(
                "cluster:\n  name: acme-prod\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n",
            ))
        })
        .0,
        audit: scripted_read(|| Ok(paged(vec![audit_record()]))).0,
        ..quiet_reads()
    }
}

pub(super) async fn page_as(
    reads: AdminReads,
    claims: serde_json::Value,
    path: &str,
) -> (Harness, Reply) {
    let h = harness_over(reads, unreachable_writes()).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, claims, None).await;
    let reply = browser.get(&h.app, path).await;
    (h, reply)
}

async fn viewer_page(path: &str) -> Reply {
    page_as(everything(), viewer(), path).await.1
}

#[tokio::test]
async fn the_overview_shows_the_four_current_counts_each_with_its_label() {
    let page = viewer_page("/ui/").await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for (label, value) in [
        ("Calls in flight", "214"),
        ("Queue depth", "42"),
        ("Registrations", "3"),
        ("Free credits", "0"),
    ] {
        let (_before, rest) = page
            .body
            .split_once(&format!("<span class=\"stat-label\">{label}</span>"))
            .unwrap_or_else(|| panic!("{label}: {}", page.body));
        let (stat, _after) = rest.split_once("</a>").unwrap();
        assert!(
            stat.contains(&format!("<span class=\"stat-value\">{value}")),
            "{label}"
        );
    }
}

#[tokio::test]
async fn the_overview_names_what_needs_attention_from_current_values() {
    let page = viewer_page("/ui/").await;

    assert!(page.body.contains("Needs attention"), "{}", page.body);
    assert!(
        page.body
            .contains("<code class=\"mono\">blue</code> has no free credits"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("acme.orders.v1.Orders/Ship"),
        "{}",
        page.body
    );
    assert!(page.body.contains("is INVALID"), "{}", page.body);
}

#[tokio::test]
async fn the_overview_lists_calls_in_progress_and_nodes_with_their_version() {
    let page = viewer_page("/ui/").await;

    assert!(
        page.body.contains(&format!("href=\"/ui/calls/{CALL}\"")),
        "{}",
        page.body
    );
    assert!(page.body.contains("Calls in progress"), "{}", page.body);
    assert!(page.body.contains("1.4.2"), "{}", page.body);
}

#[tokio::test]
async fn the_overview_refreshes_by_polling_every_two_seconds() {
    let page = viewer_page("/ui/").await;

    assert!(page.body.contains("hx-get=\"/ui/\""), "{}", page.body);
    assert!(
        page.body.contains("hx-trigger=\"every 2s\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("hx-select=\"#live\""), "{}", page.body);
    assert!(page.body.contains("data-live-toggle"), "{}", page.body);
}

#[tokio::test]
async fn the_rail_badges_come_from_the_current_counts_and_ops() {
    let page = viewer_page("/ui/ops").await;

    assert!(page.body.contains("42 calls queued"), "{}", page.body);
    assert!(page.body.contains("1 op INVALID"), "{}", page.body);
    assert!(page.body.contains("1 group out of credit"), "{}", page.body);
    assert!(page.body.contains("2 problems"), "{}", page.body);
}

#[tokio::test]
async fn a_calls_page_lists_each_call_with_its_state_and_a_link_to_it() {
    let page = viewer_page("/ui/calls").await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("<h1>Calls</h1>"));
    assert!(
        page.body.contains(&format!("href=\"/ui/calls/{CALL}\"")),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("class=\"badge st st-running\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("billing-ui"), "{}", page.body);
}

#[tokio::test]
async fn the_filters_of_the_calls_page_reach_the_read() {
    let (calls, queries) =
        scripted_read(|| Ok(CallsShown::Complete(paged(Vec::<CallSummary>::new()))));
    let reads = AdminReads {
        calls_shown: calls,
        ..everything()
    };
    let h = harness_over(reads, unreachable_writes()).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, viewer(), None).await;

    let page = browser
        .get(&h.app, "/ui/calls?op=acme.orders.v1.Orders%2FCreate&state=RUNNING&tenant=acme&client_id=billing-ui")
        .await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let asked: Vec<(CallFilter, Page)> = queries.received();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0.op, Some(op(CREATE)));
    assert_eq!(asked[0].0.tenant.as_deref(), Some("acme"));
    assert_eq!(asked[0].0.client_id.as_deref(), Some("billing-ui"));
    assert!(
        page.body.contains("value=\"acme\""),
        "the filter form keeps what was asked: {}",
        page.body
    );
}

#[tokio::test]
async fn a_calls_page_with_a_next_cursor_offers_next_and_previous_returns_through_the_cursors_visited()
 {
    let summary = calls_test::summary(CALL, CallState::Completed, None);
    let (calls, queries) = scripted_read(move || {
        Ok(CallsShown::Complete(Paged {
            items: vec![summary.clone()],
            next: Some(Cursor::try_from("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01").unwrap()),
        }))
    });
    let h = harness_over(
        AdminReads {
            calls_shown: calls,
            ..everything()
        },
        unreachable_writes(),
    )
    .await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, viewer(), None).await;

    let first = browser.get(&h.app, "/ui/calls").await;
    let second = browser
        .get(
            &h.app,
            "/ui/calls?cursor=c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01&prev=",
        )
        .await;

    assert!(
        first
            .body
            .contains("cursor=c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01"),
        "{}",
        first.body
    );
    assert!(
        !first.body.contains(">Previous<"),
        "the first page has no previous: {}",
        first.body
    );
    assert!(second.body.contains(">Previous<"), "{}", second.body);
    let asked: Vec<(CallFilter, Page)> = queries.received();
    assert_eq!(
        asked[1]
            .1
            .after
            .as_ref()
            .map(ToString::to_string)
            .as_deref(),
        Some("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01")
    );
}

#[tokio::test]
async fn the_calls_page_polls_only_while_it_shows_calls_that_are_not_over() {
    let live_page = viewer_page("/ui/calls?state=NON_TERMINAL").await;
    let done_page = viewer_page("/ui/calls?state=COMPLETED").await;

    assert!(
        live_page.body.contains("hx-trigger=\"every 2s\""),
        "{}",
        live_page.body
    );
    assert!(!done_page.body.contains("hx-trigger"), "{}", done_page.body);
}

#[tokio::test]
async fn a_finished_unary_call_shows_its_outcome_its_attempts_and_facts_and_never_a_payload_or_a_token()
 {
    let page = viewer_page(&format!("/ui/calls/{CALL}")).await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains(CALL), "{}", page.body);
    assert!(
        page.body.contains("class=\"att "),
        "an attempt is listed: {}",
        page.body
    );
    assert!(
        page.body.contains("class=\"badge st st-completed\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("billing-ui"), "{}", page.body);
    assert!(
        !page.body.contains("hx-trigger"),
        "a finished call is not polled: {}",
        page.body
    );
    for planted in [
        "request-card-4111111111111111",
        "user-token-eyJ",
        "forward-blob-planted",
        "error-payload-planted",
    ] {
        assert!(!page.body.contains(planted), "{planted}");
    }
}

#[tokio::test]
async fn a_finished_unary_call_draws_its_attempt_on_a_time_axis_of_shapes_with_no_style_and_keeps_the_list()
 {
    let page = viewer_page(&format!("/ui/calls/{CALL}")).await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let axis = [
        "<svg class=\"axis\" width=\"100%\" height=\"18\" viewBox=\"0 0 100 18\" preserveAspectRatio=\"none\" role=\"img\" aria-label=\"Attempts on a time axis; the list below says the same\">",
        "<rect class=\"axis-bar axis-warn\" x=\"33.33\" y=\"0\" width=\"66.67\" height=\"14\"><title>Attempt 1: APP_ERROR after 2 s</title></rect>",
        "</svg>",
    ];
    let drawn: String = axis.concat();
    assert!(page.body.contains(&drawn), "{}", page.body);
    assert!(
        !page.body.contains("axis-now"),
        "a finished call marks no now: {}",
        page.body
    );
    assert!(
        page.body.contains("<ol class=\"timeline\">"),
        "the list stays the accessible text of the same attempts: {}",
        page.body
    );
    assert!(
        !page.body.contains("style="),
        "an inline style is what the Content-Security-Policy forbids: {}",
        page.body
    );
}

/// The record of each shape of a call page that draws an axis: a running unary call, a Broadcast over three groups
/// finished and running, and a streaming call.
fn records_with_an_axis() -> Vec<(&'static str, ostrel_core::call_listing::CallRecord)> {
    let mut running = unary();
    running.state = CallState::Running;
    running.outcome = None;
    let attempt = &mut running.branches[0].attempts[0];
    attempt.outcome = None;
    attempt.ended_at = None;
    let broadcast = |running: bool| {
        let mut record = broadcast_record(running);
        let template = record
            .branches
            .first()
            .cloned()
            .expect("the fixture has a branch");
        record.branches = ["audit", "billing", "ledger"]
            .into_iter()
            .map(|group| {
                let mut branch = template.clone();
                branch.branch = Branch::Group(group.parse().unwrap());
                branch
            })
            .collect();
        record
    };
    let mut streaming = unary();
    streaming.init.exchange_pattern = ExchangePattern::Channel.into();
    streaming.state = CallState::Running;
    streaming.outcome = None;
    vec![
        ("a running unary call", running),
        ("a finished Broadcast", broadcast(false)),
        ("a running Broadcast", broadcast(true)),
        ("a streaming call", streaming),
    ]
}

#[tokio::test]
async fn no_shape_of_the_call_page_that_draws_an_axis_carries_a_style() {
    for (shape, record) in records_with_an_axis() {
        let streams = if shape == "a streaming call" {
            scripted_read(|| {
                Ok(Some(StreamView {
                    up: None,
                    down: None,
                }))
            })
            .0
        } else {
            everything().streams
        };
        let reads = AdminReads {
            call: scripted_read(move || Ok(Some(record.clone()))).0,
            streams,
            ..everything()
        };

        let (_h, page) = page_as(reads, viewer(), &format!("/ui/calls/{CALL}")).await;

        assert_eq!(page.status, StatusCode::OK, "{shape}: {}", page.body);
        assert!(
            page.body.contains("<svg class=\"axis\""),
            "{shape} draws an axis: {}",
            page.body
        );
        assert!(
            !page.body.contains("style="),
            "{shape}: an inline style is what the Content-Security-Policy forbids: {}",
            page.body
        );
    }
}

#[tokio::test]
async fn a_running_call_marks_now_on_its_axis_and_draws_its_live_attempt() {
    let mut running = unary();
    running.state = CallState::Running;
    running.outcome = None;
    let attempt = &mut running.branches[0].attempts[0];
    attempt.outcome = None;
    attempt.ended_at = None;
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(running.clone()))).0,
        ..everything()
    };

    let (_h, page) = page_as(reads, viewer(), &format!("/ui/calls/{CALL}")).await;

    assert!(
        page.body.contains(
            "<rect class=\"axis-bar axis-live\" x=\"3.33\" y=\"0\" width=\"0.50\" height=\"14\"><title>Attempt 1: running for 0 ms</title></rect>"
        ),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("<line class=\"axis-now\" x1=\"0.00\" x2=\"0.00\" y1=\"0\" y2=\"18\"/>"),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn a_running_call_is_polled_and_a_call_nobody_holds_is_a_page_that_says_so() {
    let mut running = unary();
    running.state = CallState::Running;
    running.outcome = None;
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(running.clone()))).0,
        ..everything()
    };
    let (_h, live_page) = page_as(reads, viewer(), &format!("/ui/calls/{CALL}")).await;
    let reads = AdminReads {
        call: scripted_read(|| Ok(None)).0,
        ..everything()
    };
    let (_h2, absent) = page_as(reads, viewer(), &format!("/ui/calls/{CALL}")).await;

    assert!(
        live_page.body.contains("hx-trigger=\"every 2s\""),
        "{}",
        live_page.body
    );
    assert_eq!(absent.status, StatusCode::NOT_FOUND);
    assert!(
        absent.body.contains("no call has this id"),
        "{}",
        absent.body
    );
}

#[tokio::test]
async fn a_broadcast_call_shows_its_collect_policy_and_one_branch_per_group_with_the_decided_result()
 {
    let mut record = call_detail_test::record();
    record.collect = Some(CollectRule::All);
    let template = record
        .branches
        .first()
        .cloned()
        .expect("the fixture has a branch");
    record.branches = ["audit", "billing", "ledger"]
        .into_iter()
        .map(|group| {
            let mut branch = template.clone();
            branch.branch = Branch::Group(group.parse().unwrap());
            branch
        })
        .collect();
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(record.clone()))).0,
        ..everything()
    };

    let (_h, page) = page_as(reads, viewer(), &format!("/ui/calls/{CALL}")).await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Collect"), "{}", page.body);
    for group in ["audit", "billing", "ledger"] {
        assert!(
            page.body
                .contains(&format!("<h3 class=\"branch-title\">{group}</h3>")),
            "{group}: {}",
            page.body
        );
    }
    assert_eq!(page.body.matches("class=\"panel branch\"").count(), 3);
}

fn broadcast_record(running: bool) -> ostrel_core::call_listing::CallRecord {
    let mut record = call_detail_test::record();
    record.collect = Some(CollectRule::All);
    if running {
        record.state = CallState::Running;
        record.outcome = None;
    }
    record
}

#[tokio::test]
async fn a_finished_broadcast_offers_no_reveal_since_the_results_of_a_broadcast_are_never_shown() {
    let record = broadcast_record(false);
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(record.clone()))).0,
        ..everything()
    };

    let (_h, page) = page_as(reads, admin(), &format!("/ui/calls/{CALL}")).await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(!page.body.contains("Reveal result"), "{}", page.body);
    assert!(!page.body.contains("id=\"p-reveal\""), "{}", page.body);
}

#[tokio::test]
async fn a_running_broadcast_offers_the_reveal_of_its_request() {
    let record = broadcast_record(true);
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(record.clone()))).0,
        ..everything()
    };

    let (_h, page) = page_as(reads, admin(), &format!("/ui/calls/{CALL}")).await;

    assert!(page.body.contains("Reveal request"), "{}", page.body);
}

#[tokio::test]
async fn a_streaming_call_shows_the_sequence_bytes_grant_and_close_of_each_channel_and_no_item() {
    let mut record = unary();
    record.init.exchange_pattern = ExchangePattern::Channel.into();
    record.state = CallState::Running;
    record.outcome = None;
    let channel = |last| ChannelView {
        last_seq: last,
        bytes_sent: last * 100,
        granted_seq: 9,
        granted_bytes: 4096,
        half_closed: last == 4,
    };
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(record.clone()))).0,
        streams: scripted_read(move || {
            Ok(Some(StreamView {
                up: Some(channel(4)),
                down: Some(channel(1)),
            }))
        })
        .0,
        ..everything()
    };

    let (_h, page) = page_as(reads, viewer(), &format!("/ui/calls/{CALL}")).await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("<h3 class=\"branch-title\">up</h3>"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("<h3 class=\"branch-title\">down</h3>"),
        "{}",
        page.body
    );
    assert!(page.body.contains("half-closed"), "{}", page.body);
    assert!(page.body.contains("4096"), "{}", page.body);
    assert!(
        !page.body.to_ascii_lowercase().contains("payload"),
        "no item is shown: {}",
        page.body
    );
}

#[tokio::test]
async fn the_ops_page_lists_each_op_with_its_validity_and_its_invalid_reason() {
    let page = viewer_page("/ui/ops").await;

    assert!(page.body.contains("<h1>Ops</h1>"));
    assert!(
        page.body
            .contains("href=\"/ui/ops/acme.orders.v1.Orders%2FCreate\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("INVALID"), "{}", page.body);
}

#[tokio::test]
async fn an_op_page_shows_each_policy_field_with_the_layer_that_supplied_it_and_its_groups() {
    let mut invalid = ops_test::view(CREATE);
    invalid.invalid_reasons = vec!["the timeout is longer than the contract allows".to_owned()];
    let reads = AdminReads {
        op: scripted_read(move || Ok(Some(invalid.clone()))).0,
        ..everything()
    };
    let (_h, page) = page_as(reads, viewer(), "/ui/ops/acme.orders.v1.Orders%2FCreate").await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body
            .contains("the timeout is longer than the contract allows"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("class=\"ly ly-builtin\""),
        "{}",
        page.body
    );
    for group in ["billing", "audit"] {
        assert!(page.body.contains(group), "{group}");
    }
    assert!(page.body.contains("Effective policy"));
}

#[tokio::test]
async fn the_registrations_page_shows_groups_leases_credits_labels_sdk_and_node() {
    let page = viewer_page("/ui/registrations").await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for shown in ["orders-app", "blue", "ostrel-rust/1.4.2", "zone", "a"] {
        assert!(page.body.contains(shown), "{shown}: {}", page.body);
    }
    assert!(
        page.body.contains("n_0192f8a4"),
        "the node is its shortened id: {}",
        page.body
    );
    assert!(
        !page.body.contains("ostrel-0"),
        "no pod name is invented: {}",
        page.body
    );
}

#[tokio::test]
async fn the_contracts_page_lists_contracts_and_a_contract_shows_its_proto_its_ops_and_its_history()
{
    let list = viewer_page("/ui/contracts").await;
    let detail = viewer_page("/ui/contracts/acme.orders.v1").await;

    assert!(
        list.body.contains("href=\"/ui/contracts/acme.orders.v1\""),
        "{}",
        list.body
    );
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    assert!(
        detail.body.contains("package acme.orders.v1;"),
        "{}",
        detail.body
    );
    assert!(
        detail.body.contains("class=\"code code-proto\""),
        "{}",
        detail.body
    );
    assert!(
        detail
            .body
            .contains("href=\"/ui/contracts/acme.orders.v1/revisions/2\""),
        "{}",
        detail.body
    );
    assert!(detail.body.contains("Orders/Create"), "{}", detail.body);
}

#[tokio::test]
async fn a_revision_page_and_the_diff_page_show_the_breaking_report() {
    let revision = viewer_page("/ui/contracts/acme.orders.v1/revisions/2").await;
    let diff = viewer_page("/ui/contracts/acme.orders.v1/diff?from=1&to=2").await;

    assert_eq!(revision.status, StatusCode::OK, "{}", revision.body);
    assert_eq!(diff.status, StatusCode::OK, "{}", diff.body);
    assert!(diff.body.contains("FIELD_DELETED"), "{}", diff.body);
    assert!(
        diff.body.contains("acme.orders.v1.CreateOrder.quantity"),
        "{}",
        diff.body
    );
}

#[tokio::test]
async fn the_check_form_takes_a_package_and_a_descriptor_set_and_posts_to_the_ui() {
    let page = viewer_page("/ui/contracts/check").await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("hx-post=\"/ui/contracts/check\""),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("enctype=\"multipart/form-data\""),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("name=\"descriptor_set\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("name=\"package\""), "{}", page.body);
}

#[tokio::test]
async fn the_dedup_page_shows_a_record_without_its_request_hash_to_an_operator() {
    let operator_reads = everything();
    let (_h, page) = page_as(
        operator_reads,
        operator(),
        &format!("/ui/dedup?op={CREATE}&scope=billing-ui&key=order-77"),
    )
    .await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains(CALL), "{}", page.body);
    assert!(!page.body.contains("abababab"), "{}", page.body);
}

#[tokio::test]
async fn the_clients_nodes_and_listeners_pages_show_what_their_routes_answer() {
    let clients = viewer_page("/ui/clients").await;
    let nodes = viewer_page("/ui/nodes").await;

    assert!(
        clients.body.contains("orders-app") && clients.body.contains("payments"),
        "{}",
        clients.body
    );
    assert!(
        nodes.body.contains("n_0192f8a4") && nodes.body.contains("1.4.2"),
        "{}",
        nodes.body
    );
    assert!(
        nodes.body.contains("internal"),
        "the listeners of the node: {}",
        nodes.body
    );
}

#[tokio::test]
async fn the_config_and_audit_pages_are_an_admins_and_say_so_to_everyone_else_without_reading() {
    let (config_read, config_queries) = scripted_read(|| {
        Ok(config_test::canonical(
            "cluster:\n  name: acme-prod\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n",
        ))
    });
    let (audit_read, audit_queries) = scripted_read(|| Ok(paged(vec![audit_record()])));
    let reads = AdminReads {
        config: config_read,
        audit: audit_read,
        ..everything()
    };
    let h = harness_over(reads, unreachable_writes()).await;
    let guard = h.log.guard();
    let mut viewer_browser = Browser::default();
    h.sign_in(&mut viewer_browser, viewer(), None).await;
    let mut admin_browser = Browser::default();
    h.sign_in(&mut admin_browser, admin(), None).await;

    let denied_config = viewer_browser.get(&h.app, "/ui/config").await;
    let denied_audit = viewer_browser.get(&h.app, "/ui/audit").await;
    let config = admin_browser.get(&h.app, "/ui/config").await;
    let audit = admin_browser
        .get(&h.app, "/ui/audit?action=call.cancelled")
        .await;

    drop(guard);
    for denied in [&denied_config, &denied_audit] {
        assert_eq!(denied.status, StatusCode::FORBIDDEN);
        assert!(denied.body.contains("problem-forbidden"), "{}", denied.body);
        assert!(
            denied
                .body
                .contains("needs the <strong>admin</strong> role"),
            "{}",
            denied.body
        );
    }
    assert_eq!(
        config_queries.received().len(),
        1,
        "only the admin's request read the config"
    );
    assert_eq!(
        audit_queries.received().len(),
        1,
        "only the admin's request read the audit log"
    );
    assert!(
        config.body.contains("sha256:"),
        "the hash of the config: {}",
        config.body
    );
    assert!(config.body.contains("ConfigMap"), "{}", config.body);
    assert!(
        audit.body.contains("call.cancelled") && audit.body.contains("ann"),
        "{}",
        audit.body
    );
    let log = h.log.text();
    assert_eq!(log.matches("action=control.denied").count(), 2, "{log}");
    assert!(log.contains("surface=ui "), "{log}");
}

#[tokio::test]
async fn a_read_that_fails_is_shown_in_place_with_what_failed_and_the_status_of_the_problem() {
    let reads = AdminReads {
        calls_shown: scripted_read(|| {
            Err::<CallsShown, _>(ReadError::Unavailable(
                "the Backend did not answer".to_owned(),
            ))
        })
        .0,
        ..everything()
    };

    let (_h, page) = page_as(reads, viewer(), "/ui/calls").await;

    assert_eq!(page.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        page.body.contains("class=\"problem problem-error\""),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("the Backend did not answer"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("<h1>Calls</h1>"),
        "the page keeps its shell: {}",
        page.body
    );
}

#[tokio::test]
async fn a_page_without_a_session_asks_to_sign_in_whatever_page_it_is() {
    let h = harness_over(everything(), unreachable_writes()).await;
    let _guard = h.log.guard();

    for path in [
        "/ui/calls",
        "/ui/ops",
        "/ui/registrations",
        "/ui/contracts",
        "/ui/dedup",
        "/ui/clients",
        "/ui/nodes",
        "/ui/config",
        "/ui/audit",
    ] {
        let reply = Browser::default().get(&h.app, path).await;

        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{path}");
        assert!(
            reply.location().unwrap().starts_with("/ui/signin?return="),
            "{path}"
        );
    }
}

#[tokio::test]
async fn no_page_holds_an_inline_script_or_style_an_event_handler_or_a_series_over_time() {
    let h = harness_over(everything(), unreachable_writes()).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, admin(), None).await;

    for path in [
        "/ui/",
        "/ui/calls",
        &format!("/ui/calls/{CALL}"),
        "/ui/ops",
        "/ui/ops/acme.orders.v1.Orders%2FCreate",
        "/ui/registrations",
        "/ui/contracts",
        "/ui/contracts/acme.orders.v1",
        "/ui/contracts/acme.orders.v1/revisions/2",
        "/ui/contracts/acme.orders.v1/diff?from=1&to=2",
        "/ui/contracts/check",
        "/ui/dedup",
        "/ui/clients",
        "/ui/nodes",
        "/ui/config",
        "/ui/audit",
    ] {
        let page = browser.get(&h.app, path).await;

        assert_eq!(page.status, StatusCode::OK, "{path}: {}", page.body);
        assert_no_inline_code_and_no_series(&page.body, path);
        assert_eq!(page.header("cache-control"), Some("no-store"), "{path}");
    }
}

// What the review of each built page beside its reference page found the built page lacked.

fn at_index(body: &str, needle: &str) -> usize {
    body.find(needle)
        .unwrap_or_else(|| panic!("{needle} is not in {body}"))
}

#[tokio::test]
async fn the_four_counts_of_the_overview_come_in_the_order_the_reference_shows_them() {
    let page = viewer_page("/ui/").await;

    let order: Vec<usize> = [
        "Calls in flight",
        "Queue depth",
        "Free credits",
        "Registrations",
    ]
    .map(|label| {
        at_index(
            &page.body,
            &format!("<span class=\"stat-label\">{label}</span>"),
        )
    })
    .to_vec();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");
}

#[tokio::test]
async fn a_nodes_health_is_a_badge_with_an_icon_on_the_nodes_page_and_the_overview() {
    let mut alive = nodes_test::node();
    alive.lease_ends_at = Some(Ts::try_from(1_800_000_200_000_000).unwrap());
    for path in ["/ui/nodes", "/ui/"] {
        let alive = alive.clone();
        let reads = AdminReads {
            nodes: scripted_read(move || {
                Ok(ostrel_core::membership_listing::NodesAt {
                    at: Ts::try_from(1_800_000_100_000_000).unwrap(),
                    nodes: paged(vec![alive.clone()]),
                })
            })
            .0,
            ..everything()
        };
        let (_h, page) = page_as(reads, viewer(), path).await;

        assert!(
            page.body.contains("<span class=\"badge oc oc-ok\"><svg class=\"ico\" aria-hidden=\"true\"><use href=\"#i-check\"/></svg>alive</span>"),
            "{path}: {}",
            page.body
        );
    }
}

#[tokio::test]
async fn the_outcome_of_an_audit_record_is_a_badge_that_tells_it_by_its_word_and_its_icon() {
    let page = page_as(everything(), admin(), "/ui/audit").await.1;

    assert!(
        page.body.contains("class=\"badge oc oc-ok\"") && page.body.contains("accepted</span>"),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn the_call_panel_gives_the_pattern_the_user_the_idempotency_key_the_trace_and_the_stop_grace()
 {
    let page = viewer_page(&format!("/ui/calls/{CALL}")).await;

    for (label, shown) in [
        ("Pattern", "REQUEST_RESPONSE"),
        ("User", "ann"),
        ("Idempotency key", "order-77"),
        ("Trace", "0af7651916cd43dd8448eb211c80319c"),
        ("Stop grace", "5 s"),
    ] {
        let (_before, rest) = page
            .body
            .split_once(&format!("<dt>{label}</dt>"))
            .unwrap_or_else(|| panic!("{label}: {}", page.body));
        let (row, _after) = rest.split_once("</div>").unwrap();
        assert!(row.contains(shown), "{label}: {row}");
    }
}

#[tokio::test]
async fn a_finished_call_in_the_list_says_how_many_attempts_it_took_and_whether_it_executed() {
    let reads = AdminReads {
        calls_shown: scripted_read(|| {
            Ok(CallsShown::Complete(paged(vec![calls_test::summary(
                CALL,
                CallState::Completed,
                Some(ostrel_gateway_proto::ostrel::gateway::v1::Outcome {
                    code: ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode::Ok.into(),
                    executed: ostrel_gateway_proto::ostrel::gateway::v1::Executed::Yes.into(),
                    attempts: 2,
                    ..Default::default()
                }),
            )])))
        })
        .0,
        ..everything()
    };

    let (_h, page) = page_as(reads, viewer(), "/ui/calls").await;

    assert!(
        page.body.contains("2 attempts · executed YES"),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn an_op_page_has_the_legend_of_the_layers_the_facts_of_the_op_and_a_link_to_its_calls() {
    let page = viewer_page("/ui/ops/acme.orders.v1.Orders%2FCreate").await;

    assert!(
        page.body.contains("<h2 id=\"p-layers\">Layers</h2>"),
        "{}",
        page.body
    );
    for layer in ["builtin", "cluster", "service", "op", "group_override"] {
        assert!(
            page.body
                .contains(&format!("<span class=\"ly ly-{layer}\">{layer}</span>")),
            "{layer}"
        );
    }
    assert!(page.body.contains("live groups"), "{}", page.body);
    assert!(page.body.contains("registrations"), "{}", page.body);
    assert!(
        page.body
            .contains("href=\"/ui/calls?op=acme.orders.v1.Orders%2FCreate\""),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("cols cols-detail"),
        "the policy is the wide column"
    );
}

#[tokio::test]
async fn the_ops_list_counts_its_ops_names_where_each_is_exposed_and_filters_by_text_and_by_validity()
 {
    let page = viewer_page("/ui/ops").await;
    let invalid = viewer_page("/ui/ops?invalid=1").await;
    let found = viewer_page("/ui/ops?q=Orders%2FCreate").await;
    let none = viewer_page("/ui/ops?q=nothing-is-called-this").await;

    assert!(page.body.contains("ops in"), "{}", page.body);
    assert!(
        page.body.contains("<th scope=\"col\">Expose</th>"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("<label for=\"f-q\">Find</label>"),
        "{}",
        page.body
    );
    assert!(page.body.contains("INVALID only"), "{}", page.body);
    assert!(
        invalid.body.contains("INVALID")
            && !invalid.body.contains("class=\"badge oc oc-ok\">valid"),
        "{}",
        invalid.body
    );
    assert!(found.body.contains("Orders%2FCreate"), "{}", found.body);
    assert!(!none.body.contains("href=\"/ui/ops/"), "{}", none.body);
}

#[tokio::test]
async fn a_contract_page_offers_the_diff_against_the_revision_before_and_lists_its_revisions_with_their_hashes()
 {
    let page = viewer_page("/ui/contracts/acme.orders.v1").await;

    assert!(
        page.body
            .contains("href=\"/ui/contracts/acme.orders.v1/diff?from=1&amp;to=2\"")
            || page
                .body
                .contains("href=\"/ui/contracts/acme.orders.v1/diff?from=1&to=2\""),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("<th scope=\"col\">Content hash</th>"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("<th scope=\"col\">Pushed by</th>"),
        "{}",
        page.body
    );
    assert!(page.body.contains("diff vs 1"), "{}", page.body);
}

#[tokio::test]
async fn the_diff_page_tells_each_change_by_a_sign_the_kind_of_element_and_a_word() {
    let page = viewer_page("/ui/contracts/acme.orders.v1/diff?from=1&to=2").await;

    assert!(
        page.body.contains("class=\"chg chg-removed\""),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("class=\"chg chg-changed\""),
        "{}",
        page.body
    );
    assert!(
        page.body
            .to_lowercase()
            .contains("<span class=\"chg-el\">field</span>"),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("<span class=\"chg-word\">removed</span>"),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn the_contracts_list_gives_each_contracts_content_hash_shortened_with_the_whole_in_a_tooltip()
 {
    let page = viewer_page("/ui/contracts").await;

    assert!(
        page.body.contains("<th scope=\"col\">Content hash</th>"),
        "{}",
        page.body
    );
    assert!(page.body.contains("title=\"sha256:"), "{}", page.body);
}

/// Where the element opened at `from` ends, counting the `div`s inside it.
pub(super) fn end_of_div(body: &str, from: usize) -> usize {
    let mut depth = 0_usize;
    let mut at = from;
    while let Some(next) = body.get(at..).and_then(|rest| rest.find("div")) {
        let position = at + next;
        let opens = body.get(position.saturating_sub(1)..position) == Some("<");
        let closes = body.get(position.saturating_sub(2)..position) == Some("</");
        if closes {
            depth -= 1;
            if depth == 0 {
                return position;
            }
        } else if opens {
            depth += 1;
        }
        at = position + 3;
    }
    body.len()
}

#[tokio::test]
async fn the_place_a_revealed_payload_appears_in_is_outside_the_region_the_poll_replaces() {
    let mut running = unary();
    running.state = CallState::Running;
    running.outcome = None;
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(running.clone()))).0,
        ..everything()
    };

    let (_h, page) = page_as(reads, admin(), &format!("/ui/calls/{CALL}")).await;

    let live = page.body.find("<div id=\"live\"").expect("the live region");
    let out = page
        .body
        .find("id=\"reveal-out\"")
        .expect("the reveal output");
    assert!(
        page.body.contains("hx-target=\"#reveal-out\""),
        "{}",
        page.body
    );
    assert!(out > end_of_div(&page.body, live), "{}", page.body);
}
