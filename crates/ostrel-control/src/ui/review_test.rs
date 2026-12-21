//! What the review of the UI's pages and actions found: bounded bodies, an expired session on a poll, lists the
//! UI reads past one page, a revision at an escaped path, and the notes a page owes where it cannot do what its
//! button says.

use axum::http::{Method, StatusCode};
use ostrel_core::call_listing::{CallState, Cursor, Paged};
use ostrel_core::cancellation::CancelReason;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::{PolicySnapshot, policy_snapshot};

use super::pages_test::{CALL, everything, page_as, unary};
use super::test_support::*;
use crate::admin_api::test_support::{scripted_read, scripted_write, unreachable_writes};
use crate::admin_api::{AdminReads, AdminWrites, CancelAnswer, WriteError, nodes_test, ops_test};

const FORM: &str = "application/x-www-form-urlencoded";
const BODY_OF_TWO_KIB_MORE_THAN_AN_ACTION_TAKES: usize = 70 * 1024;

#[tokio::test]
async fn the_dialog_that_cancels_matching_calls_says_where_the_since_window_is_not_applied() {
    let path = "/ui/calls?op=acme.orders.v1.Orders%2FCreate";
    let (_h, with) = page_as(everything(), operator(), &format!("{path}&since=1h")).await;
    let (_h2, without) = page_as(everything(), operator(), path).await;

    assert!(with.body.contains("is not applied"), "{}", with.body);
    assert!(!without.body.contains("is not applied"), "{}", without.body);
}

#[tokio::test]
async fn an_expired_session_on_a_poll_is_told_to_the_page_by_a_redirect_it_follows() {
    let h = harness_over(everything(), unreachable_writes()).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;
    h.clock
        .advance(SESSION_TTL + std::time::Duration::from_secs(1));

    let poll = browser
        .send_with(
            &h.app,
            Method::GET,
            "/ui/calls",
            &[],
            None,
            &[("hx-request", "true")],
        )
        .await;
    let page = browser
        .send_with(&h.app, Method::GET, "/ui/calls", &[], None, &[])
        .await;

    assert_eq!(poll.status, StatusCode::OK, "{}", poll.body);
    assert!(
        poll.header("hx-redirect")
            .is_some_and(|to| to.starts_with("/ui/signin?error=session_ended")),
        "{:?}",
        poll.headers
    );
    assert_eq!(page.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn a_streaming_call_shows_the_idle_timeout_its_policy_gave_it() {
    let mut record = unary();
    record.init.exchange_pattern = ExchangePattern::Channel.into();
    record.state = CallState::Running;
    record.outcome = None;
    record.init.policy = Some(PolicySnapshot {
        stream: Some(policy_snapshot::Stream {
            idle_timeout_ms: 300_000,
            ..policy_snapshot::Stream::default()
        }),
        ..PolicySnapshot::default()
    });
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(record.clone()))).0,
        streams: scripted_read(|| Ok(None)).0,
        ..everything()
    };

    let (_h, page) = page_as(reads, viewer(), &format!("/ui/calls/{CALL}")).await;

    assert!(page.body.contains("Idle timeout"), "{}", page.body);
    assert!(page.body.contains("5 min"), "{}", page.body);
}

fn cancelling() -> (
    AdminWrites,
    crate::admin_api::test_support::Commands<(CallId, String, CancelReason)>,
) {
    let (cancel, commands) =
        scripted_write(|| -> Result<Option<CancelAnswer>, WriteError> { Ok(None) });
    (
        AdminWrites {
            cancel,
            ..unreachable_writes()
        },
        commands,
    )
}

async fn post_raw(
    claims: serde_json::Value,
    path: &str,
    content_type: &str,
    body: Vec<u8>,
) -> (
    Reply,
    crate::admin_api::test_support::Commands<(CallId, String, CancelReason)>,
) {
    let (writes, commands) = cancelling();
    let h = harness_over(everything(), writes).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, claims, None).await;
    let token = csrf_token_of(&browser.get(&h.app, "/ui/no-such-page").await.body);
    let reply = browser
        .send_raw_body(
            &h.app,
            Method::POST,
            path,
            Some(PUBLIC_URL),
            (content_type, body),
            &[("x-csrf-token", &token)],
        )
        .await;
    (reply, commands)
}

fn reason_of(length: usize) -> Vec<u8> {
    format!("reason={}", "a".repeat(length)).into_bytes()
}

#[tokio::test]
async fn an_action_whose_body_is_over_its_limit_is_refused_413_and_does_nothing() {
    let (reply, commands) = post_raw(
        operator(),
        &format!("/ui/calls/{CALL}/cancel"),
        FORM,
        reason_of(BODY_OF_TWO_KIB_MORE_THAN_AN_ACTION_TAKES),
    )
    .await;

    assert_eq!(
        reply.status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        reply.body
    );
    assert_eq!(commands.received(), Vec::new());
}

#[tokio::test]
async fn a_role_that_lacks_an_action_is_refused_before_a_big_body_is_read() {
    let (reply, commands) = post_raw(
        viewer(),
        &format!("/ui/calls/{CALL}/cancel"),
        FORM,
        reason_of(BODY_OF_TWO_KIB_MORE_THAN_AN_ACTION_TAKES),
    )
    .await;

    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
    assert_eq!(commands.received(), Vec::new());
}

#[tokio::test]
async fn a_contract_check_may_carry_a_descriptor_set_of_sixteen_mebibytes_and_no_more() {
    let (over, _commands) = post_raw(
        viewer(),
        "/ui/contracts/check",
        "multipart/form-data; boundary=X",
        vec![b'x'; 16 * 1024 * 1024 + 1],
    )
    .await;

    assert_eq!(over.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", over.body);
}

#[tokio::test]
async fn a_list_the_ui_reads_whole_that_has_more_says_so_instead_of_showing_a_part_as_all() {
    let more = || {
        Ok(Paged {
            items: vec![ops_test::view("acme.orders.v1.Orders/Create")],
            next: Some(Cursor::try_from("acme.orders.v1.Orders/Create").unwrap()),
        })
    };
    let (ops, asked) = scripted_read(more);
    let reads = AdminReads {
        ops,
        ..everything()
    };

    let (_h, page) = page_as(reads, viewer(), "/ui/ops").await;
    let (_h2, complete) = page_as(everything(), viewer(), "/ui/ops").await;

    assert!(page.body.contains("Only the first"), "{}", page.body);
    assert!(
        !complete.body.contains("Only the first"),
        "{}",
        complete.body
    );
    assert!(
        asked.received().len() <= 20,
        "the reads follow the cursors to a bound"
    );
}

#[tokio::test]
async fn a_revision_at_a_percent_escaped_path_is_read_as_the_revision_it_names() {
    let (_h, page) = page_as(
        everything(),
        viewer(),
        "/ui/contracts/acme%2Eorders%2Ev1/revisions/%32",
    )
    .await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
}

#[tokio::test]
async fn the_idempotency_key_is_one_row_of_the_call_panel() {
    let (_h, page) = page_as(everything(), viewer(), &format!("/ui/calls/{CALL}")).await;

    assert_eq!(
        page.body.matches("Idempotency key").count(),
        1,
        "{}",
        page.body
    );
}

#[tokio::test]
async fn the_contract_check_form_is_for_the_page_that_runs_scripts_and_has_no_post_of_its_own() {
    let (_h, page) = page_as(everything(), viewer(), "/ui/contracts/check").await;

    assert!(
        page.body.contains("hx-post=\"/ui/contracts/check\""),
        "{}",
        page.body
    );
    assert!(
        !page.body.contains("action=\"/ui/contracts/check\""),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn a_node_with_no_lease_end_shows_no_health_badge_at_all() {
    let (_h, page) = page_as(everything(), viewer(), "/ui/nodes").await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        !page.body.contains("#i-alert\"/></svg></span>"),
        "{}",
        page.body
    );
    assert!(nodes_test::node().lease_ends_at.is_none());
}

#[tokio::test]
async fn a_request_the_role_or_the_token_refuses_is_answered_without_waiting_for_the_end_of_its_body()
 {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt as _;

    let (writes, _commands) = cancelling();
    let h = harness_over(everything(), writes).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, viewer(), None).await;
    let token = csrf_token_of(&browser.get(&h.app, "/ui/no-such-page").await.body);
    let session = browser.cookie(SESSION_COOKIE).unwrap().to_owned();
    let endless = || Body::from_stream(Endless(false));
    let post =
        |headers: &[(&str, &str)]| {
            let mut request = Request::builder()
                .method(Method::POST)
                .uri(format!("/ui/calls/{CALL}/cancel"))
                .header("content-type", FORM)
                .header("cookie", format!("{SESSION_COOKIE}={session}"))
                .header("origin", PUBLIC_URL);
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            let mut request = request.body(endless()).unwrap();
            request.extensions_mut().insert(axum::extract::ConnectInfo(
                std::net::SocketAddr::from(([10, 0, 0, 1], 40_000)),
            ));
            request
        };
    let wait = std::time::Duration::from_secs(10);

    let by_role = tokio::time::timeout(
        wait,
        h.app.clone().oneshot(post(&[("x-csrf-token", &token)])),
    )
    .await
    .expect("the viewer is refused without the end of the body")
    .unwrap();
    let by_token = tokio::time::timeout(
        wait,
        h.app.clone().oneshot(post(&[("x-csrf-token", "forged")])),
    )
    .await
    .expect("a forged token is refused without the end of the body")
    .unwrap();

    assert_eq!(by_role.status(), StatusCode::FORBIDDEN);
    assert_eq!(by_token.status(), StatusCode::FORBIDDEN);
}

/// A body that sends a few bytes and then never ends.
struct Endless(bool);

impl futures_core::Stream for Endless {
    type Item = Result<bytes::Bytes, std::convert::Infallible>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        if self.0 {
            std::task::Poll::Pending
        } else {
            self.0 = true;
            std::task::Poll::Ready(Some(Ok(bytes::Bytes::from_static(b"reason=a"))))
        }
    }
}

#[tokio::test]
async fn the_regions_that_hold_what_a_person_did_survive_a_poll_and_the_reveal_buttons_aim_at_the_one_that_does()
 {
    let mut running = unary();
    running.state = CallState::Running;
    running.outcome = None;
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(running.clone()))).0,
        ..everything()
    };

    let (_h, page) = page_as(reads, admin(), &format!("/ui/calls/{CALL}")).await;

    let live_end = {
        let from = page.body.find("<div id=\"live\"").expect("the live region");
        super::pages_test::end_of_div(&page.body, from)
    };
    for kept in [
        "id=\"reveal-out\"",
        "id=\"dlg-cancel\"",
        "id=\"action-result\"",
    ] {
        let at = page.body.find(kept).unwrap_or_else(|| panic!("no {kept}"));
        assert!(at > live_end, "{kept} is replaced by a poll");
    }
    let buttons = page
        .body
        .matches("hx-post=\"/ui/calls/")
        .filter(|_| true)
        .count();
    assert!(
        buttons >= 2,
        "the cancel form and the reveal form: {buttons}"
    );
    assert!(
        page.body.contains("name=\"part\" value=\"request\""),
        "{}",
        page.body
    );
    assert_eq!(page.body.matches("hx-target=\"#reveal-out\"").count(), 1);
}

#[tokio::test]
async fn what_a_live_region_polls_with_is_not_inherited_by_the_forms_inside_it() {
    let mut running = unary();
    running.state = CallState::Running;
    running.outcome = None;
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(running.clone()))).0,
        ..everything()
    };

    let (_h, page) = page_as(reads, admin(), &format!("/ui/calls/{CALL}")).await;

    let live_tag = page
        .body
        .split_once("<div id=\"live\"")
        .and_then(|(_before, after)| after.split_once('>'))
        .map(|(tag, _rest)| tag)
        .expect("the live region");
    assert!(live_tag.contains("hx-select=\"#live\""), "{live_tag}");
    assert!(
        live_tag.contains("hx-disinherit=\"hx-select hx-swap\""),
        "a form inside would select #live out of its own answer and swap nothing: {live_tag}"
    );
}
