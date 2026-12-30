//! A read that fails is shown as unread, never as zero or empty: the overview and the rail's badges say which read
//! could not be answered and why, while every other panel keeps what it read, and the next poll recovers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::http::StatusCode;
use ostrel_core::audit::Paged;
use ostrel_core::call_listing::{CallSummary, CallsShown};
use ostrel_core::live_counts::LiveCounts;
use ostrel_core::membership_listing::NodesAt;

use super::pages_test::{everything, paged};
use super::test_support::*;
use crate::admin_api::test_support::{failing_while, scripted_read, unreachable_writes};
use crate::admin_api::{AdminReads, OpView, Read, ReadError};

/// A switch a test flips to make a read fail and answer again.
#[derive(Clone)]
struct Down(Arc<AtomicBool>);

impl Down {
    fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    fn set(&self, down: bool) {
        self.0.store(down, Ordering::SeqCst);
    }

    fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

const COUNTS_WHY: &str = "shard 1 did not answer the counts";
const OPS_WHY: &str = "the ops could not be listed";
const CALLS_WHY: &str = "shard 1 did not answer the calls";
const NODES_WHY: &str = "the nodes could not be listed";

struct Rig {
    h: Harness,
    browser: Browser,
    counts: Down,
    ops: Down,
    calls: Down,
    nodes: Down,
}

async fn rig() -> Rig {
    let base = everything();
    let (counts, ops, calls, nodes) = (Down::new(), Down::new(), Down::new(), Down::new());
    let counts_read = base.counts.clone();
    let ops_read = base.ops.clone();
    let calls_read = base.calls_shown.clone();
    let nodes_read = base.nodes.clone();
    let reads = AdminReads {
        counts: gate(&counts, COUNTS_WHY, counts_read),
        ops: gate(&ops, OPS_WHY, ops_read),
        calls_shown: gate(&calls, CALLS_WHY, calls_read),
        nodes: gate(&nodes, NODES_WHY, nodes_read),
        ..base
    };
    let h = harness_over(reads, unreachable_writes()).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, viewer(), None).await;
    Rig {
        h,
        browser,
        counts,
        ops,
        calls,
        nodes,
    }
}

fn gate<Q: Clone + Send + 'static, T: Send + 'static>(
    down: &Down,
    why: &str,
    inner: Read<Q, T>,
) -> Read<Q, T> {
    failing_while(Arc::clone(&down.0), why, inner)
}

impl Rig {
    async fn get(&mut self, path: &str) -> String {
        let reply = self.browser.get(&self.h.app, path).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        reply.body
    }
}

fn stat_of<'a>(body: &'a str, label: &str) -> &'a str {
    let (_before, rest) = body
        .split_once(&format!("<span class=\"stat-label\">{label}</span>"))
        .unwrap_or_else(|| panic!("{label}: {body}"));
    rest.split_once("</a>").unwrap().0
}

fn panel_of<'a>(body: &'a str, id: &str) -> &'a str {
    let (_before, rest) = body
        .split_once(&format!("<h2 id=\"{id}\">"))
        .unwrap_or_else(|| panic!("{id}: {body}"));
    rest.split_once("</section>").unwrap().0
}

fn attention_of(body: &str) -> &str {
    panel_of(body, "p-attention")
}

#[tokio::test]
async fn counts_that_cannot_be_read_are_unknown_not_zero_and_the_other_panels_keep_their_data() {
    let mut rig = rig().await;
    rig.counts.set(true);

    let body = rig.get("/ui/").await;

    for label in [
        "Calls in flight",
        "Queue depth",
        "Free credits",
        "Registrations",
    ] {
        let stat = stat_of(&body, label);
        assert!(stat.contains("stat-unknown"), "{label}: {stat}");
        assert!(!stat.contains("stat-value\">0"), "{label}: {stat}");
    }
    let attention = attention_of(&body);
    assert!(attention.contains("Counts"), "{attention}");
    assert!(attention.contains("could not be read"), "{attention}");
    assert!(attention.contains(COUNTS_WHY), "{attention}");
    assert!(
        !attention.contains("Nothing needs attention."),
        "{attention}"
    );
    let groups = panel_of(&body, "p-cap");
    assert!(groups.contains("callout-bad"), "{groups}");
    assert!(groups.contains(COUNTS_WHY), "{groups}");
    assert!(!groups.contains("No Responder has registered."), "{groups}");
    let calls = panel_of(&body, "p-progress");
    assert!(calls.contains("/ui/calls/c_0192"), "{calls}");
    let nodes = panel_of(&body, "p-nodes");
    assert!(nodes.contains("1.4.2"), "{nodes}");
    assert!(
        attention.contains("is INVALID"),
        "the ops still tell what is invalid: {attention}"
    );
}

#[tokio::test]
async fn counts_that_come_back_make_the_overview_normal_again() {
    let mut rig = rig().await;
    rig.counts.set(true);
    rig.get("/ui/").await;
    rig.counts.set(false);

    let body = rig.get("/ui/").await;

    assert!(stat_of(&body, "Calls in flight").contains("stat-value\">214"));
    assert!(!body.contains("stat-unknown"), "{body}");
    assert!(!body.contains(COUNTS_WHY), "{body}");
    assert!(body.contains("blue</code> has no free credits"), "{body}");
}

#[tokio::test]
async fn ops_that_cannot_be_read_are_said_so_and_no_op_is_called_valid_by_their_silence() {
    let mut rig = rig().await;
    rig.ops.set(true);

    let body = rig.get("/ui/").await;

    let attention = attention_of(&body);
    assert!(attention.contains("Ops"), "{attention}");
    assert!(attention.contains("could not be read"), "{attention}");
    assert!(attention.contains(OPS_WHY), "{attention}");
    assert!(!attention.contains("is INVALID"), "{attention}");
    assert!(
        !attention.contains("Nothing needs attention."),
        "{attention}"
    );
    assert!(
        stat_of(&body, "Calls in flight").contains("stat-value\">214"),
        "the counts are still shown"
    );
}

#[tokio::test]
async fn ops_that_come_back_make_the_overview_normal_again() {
    let mut rig = rig().await;
    rig.ops.set(true);
    rig.get("/ui/").await;
    rig.ops.set(false);

    let body = rig.get("/ui/").await;

    assert!(!body.contains(OPS_WHY), "{body}");
    assert!(attention_of(&body).contains("is INVALID"), "{body}");
}

#[tokio::test]
async fn calls_that_cannot_be_read_are_said_in_their_panel_not_shown_as_no_call_in_progress() {
    let mut rig = rig().await;
    rig.calls.set(true);

    let body = rig.get("/ui/").await;

    let calls = panel_of(&body, "p-progress");
    assert!(calls.contains("callout-bad"), "{calls}");
    assert!(calls.contains(CALLS_WHY), "{calls}");
    assert!(!calls.contains("No call is in progress."), "{calls}");
    let attention = attention_of(&body);
    assert!(attention.contains("Calls"), "{attention}");
    assert!(attention.contains(CALLS_WHY), "{attention}");
    assert!(
        stat_of(&body, "Calls in flight").contains("stat-value\">214"),
        "the counts are still shown"
    );
    assert!(panel_of(&body, "p-nodes").contains("1.4.2"));
}

#[tokio::test]
async fn calls_that_come_back_make_the_overview_normal_again() {
    let mut rig = rig().await;
    rig.calls.set(true);
    rig.get("/ui/").await;
    rig.calls.set(false);

    let body = rig.get("/ui/").await;

    assert!(!body.contains(CALLS_WHY), "{body}");
    assert!(panel_of(&body, "p-progress").contains("/ui/calls/c_0192"));
}

#[tokio::test]
async fn nodes_that_cannot_be_read_are_said_in_their_panel_not_shown_as_no_node() {
    let mut rig = rig().await;
    rig.nodes.set(true);

    let body = rig.get("/ui/").await;

    let nodes = panel_of(&body, "p-nodes");
    assert!(nodes.contains("callout-bad"), "{nodes}");
    assert!(nodes.contains(NODES_WHY), "{nodes}");
    let attention = attention_of(&body);
    assert!(attention.contains("Nodes"), "{attention}");
    assert!(attention.contains(NODES_WHY), "{attention}");
    assert!(
        !attention.contains("Nothing needs attention."),
        "{attention}"
    );
    assert!(panel_of(&body, "p-progress").contains("/ui/calls/c_0192"));
}

#[tokio::test]
async fn nodes_that_come_back_make_the_overview_normal_again() {
    let mut rig = rig().await;
    rig.nodes.set(true);
    rig.get("/ui/").await;
    rig.nodes.set(false);

    let body = rig.get("/ui/").await;

    assert!(!body.contains(NODES_WHY), "{body}");
    assert!(panel_of(&body, "p-nodes").contains("1.4.2"));
}

#[tokio::test]
async fn nothing_needs_attention_only_when_every_read_succeeded() {
    let base = AdminReads {
        counts: scripted_read(|| {
            Ok(LiveCounts {
                sampled_at: ostrel_values::Ts::try_from(1_800_000_000_000_000).unwrap(),
                counts: ostrel_core::live_counts::ClusterCounts::default(),
            })
        })
        .0,
        ops: scripted_read(|| Ok(paged(Vec::<OpView>::new()))).0,
        calls_shown: scripted_read(|| Ok(CallsShown::Complete(paged(Vec::<CallSummary>::new())))).0,
        nodes: scripted_read(|| {
            Ok(NodesAt {
                at: ostrel_values::Ts::try_from(1_800_000_000_000_000).unwrap(),
                nodes: Paged {
                    items: Vec::new(),
                    next: None,
                },
            })
        })
        .0,
        ..everything()
    };
    let (_h, page) = super::pages_test::page_as(base, viewer(), "/ui/").await;

    assert!(attention_of(&page.body).contains("Nothing needs attention."));
    assert!(page.body.contains("No call is in progress."));
    assert!(!page.body.contains("could not be read"), "{}", page.body);
}

#[tokio::test]
async fn a_badge_whose_read_failed_is_unknown_not_zero_on_every_page() {
    let mut rig = rig().await;
    rig.counts.set(true);

    let body = rig.get("/ui/ops").await;

    assert!(!body.contains("42 calls queued"), "{body}");
    assert!(
        body.contains("calls queued: unknown"),
        "the Calls badge says it is unknown: {body}"
    );
    assert!(
        body.contains("groups out of credit: unknown"),
        "the Registrations badge says it is unknown: {body}"
    );
    assert!(
        body.contains("1 op INVALID"),
        "the ops badge is still known: {body}"
    );
}

#[tokio::test]
async fn the_ops_badge_is_unknown_when_the_ops_cannot_be_read() {
    let mut rig = rig().await;
    rig.ops.set(true);

    let body = rig.get("/ui/registrations").await;

    assert!(body.contains("ops INVALID: unknown"), "{body}");
    assert!(body.contains("42 calls queued"), "{body}");
}

#[tokio::test]
async fn the_problem_pill_never_counts_an_unread_read_as_no_problem() {
    let mut rig = rig().await;
    rig.counts.set(true);
    rig.ops.set(true);

    let body = rig.get("/ui/registrations").await;

    assert!(!body.contains("2 problems"), "{body}");
    assert!(body.contains("env-pill"), "{body}");
    assert!(body.contains("some reads failed"), "{body}");
}

#[tokio::test]
async fn the_registrations_page_says_its_groups_could_not_be_read_instead_of_listing_none() {
    let mut rig = rig().await;
    rig.counts.set(true);

    let body = rig.get("/ui/registrations").await;

    let groups = panel_of(&body, "p-groups");
    assert!(groups.contains("callout-bad"), "{groups}");
    assert!(groups.contains(COUNTS_WHY), "{groups}");
    assert!(!groups.contains("<tbody></tbody>"), "{groups}");
    assert!(
        body.contains("orders-app"),
        "the registrations are still listed: {body}"
    );
}

#[tokio::test]
async fn the_registrations_page_lists_its_groups_again_once_the_counts_answer() {
    let mut rig = rig().await;
    rig.counts.set(true);
    rig.get("/ui/registrations").await;
    rig.counts.set(false);

    let body = rig.get("/ui/registrations").await;

    let groups = panel_of(&body, "p-groups");
    assert!(!groups.contains("callout-bad"), "{groups}");
    assert!(groups.contains("blue"), "{groups}");
}
