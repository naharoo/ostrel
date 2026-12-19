use std::num::NonZeroU32;

use axum::http::StatusCode;
use ostrel_core::audit::{Cursor, Page, Paged};
use ostrel_core::membership_listing::{NodeCounts, NodeInfo, NodesAt};
use ostrel_gateway_proto::identifiers::Ts;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, roleless_token, scripted_read, unreachable_reads, viewer_token,
};

const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const PATH: &str = "/api/v1/nodes";

pub(crate) fn node() -> NodeInfo {
    NodeInfo {
        node_id: NODE.parse().unwrap(),
        version: "1.4.2".to_owned(),
        started_at: Ts::try_from(1_800_000_000_000_000).unwrap(),
        counts: None,
        lease_ends_at: None,
    }
}

fn first(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

const NOW: i64 = 1_800_000_100_000_000;

fn at(nodes: Paged<NodeInfo>) -> NodesAt {
    NodesAt {
        at: Ts::try_from(NOW).unwrap(),
        nodes,
    }
}

fn nothing() -> NodesAt {
    at(Paged {
        items: Vec::new(),
        next: None,
    })
}

pub(crate) fn listed(items: Vec<NodeInfo>) -> NodesAt {
    at(Paged { items, next: None })
}

fn leased_until(ends: i64, counts: Option<(u64, u64)>) -> NodeInfo {
    NodeInfo {
        lease_ends_at: Some(Ts::try_from(ends).unwrap()),
        counts: counts.map(|(connections, sessions)| NodeCounts {
            connections,
            sessions,
            draining: false,
        }),
        ..node()
    }
}

fn listing(
    answer: impl Fn() -> Result<NodesAt, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<Page>) {
    let (nodes, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            nodes,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn a_listing_without_a_query_asks_the_first_fifty_nodes() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"items": []}));
    assert_eq!(queries.received(), vec![first(50)]);
}

#[tokio::test]
async fn a_cursor_and_a_limit_reach_the_read() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, _body) = get_json(
        app,
        &format!("{PATH}?cursor={NODE}&limit=7"),
        &viewer_token(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        queries.received(),
        vec![Page {
            after: Some(Cursor::try_from(NODE).unwrap()),
            limit: NonZeroU32::new(7).unwrap(),
        }]
    );
}

#[tokio::test]
async fn a_parameter_the_route_does_not_take_is_refused_and_nothing_is_read() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, body) = get_json(app, &format!("{PATH}?op=x"), &viewer_token()).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "the query has an unknown parameter `op`");
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_node_is_its_id_version_and_start_time_and_the_cursor_goes_on() {
    let (app, _queries) = listing(|| {
        Ok(at(Paged {
            items: vec![node()],
            next: Some(Cursor::try_from(NODE).unwrap()),
        }))
    });

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "items": [{
                "nodeId": NODE,
                "version": "1.4.2",
                "startedAtUnixUs": 1_800_000_000_000_000_i64,
            }],
            "next": NODE,
        })
    );
}

#[tokio::test]
async fn a_token_that_grants_no_role_reads_nothing() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, _body) = get_json(app, PATH, &roleless_token()).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_cursor_the_backend_refuses_is_a_bad_request() {
    let (app, _queries) =
        listing(|| Err(ReadError::Invalid("the cursor was not issued".to_owned())));

    let (status, body) = get_json(app, &format!("{PATH}?cursor=x"), &viewer_token()).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "the cursor was not issued");
}

#[tokio::test]
async fn a_backend_that_did_not_answer_is_unavailable_and_a_failure_is_internal() {
    for (error, status) in [
        (
            ReadError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            ReadError::Internal("the nodes could not be read".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let detail = error.to_string();
        let (app, _queries) = listing(move || Err(error.clone()));

        let (answered, body) = get_json(app, PATH, &viewer_token()).await;

        assert_eq!(answered, status);
        assert_eq!(body["detail"], detail);
    }
}

async fn first_node_of(answer: NodesAt) -> serde_json::Value {
    let (app, _queries) = listing(move || Ok(answer.clone()));
    let (status, body) = get_json(app, PATH, &viewer_token()).await;
    assert_eq!(status, StatusCode::OK);
    body["items"][0].clone()
}

#[tokio::test]
async fn a_node_whose_lease_has_not_ended_is_alive_with_its_counts_and_the_end_of_its_lease() {
    let shown = first_node_of(listed(vec![leased_until(NOW + 1, Some((3, 0)))])).await;

    assert_eq!(
        shown,
        json!({
            "nodeId": NODE,
            "version": "1.4.2",
            "startedAtUnixUs": 1_800_000_000_000_000_i64,
            "health": "alive",
            "leaseEndsAtUnixUs": NOW + 1,
            "connections": 3,
            "sessions": 0,
            "draining": false,
        })
    );
}

#[tokio::test]
async fn a_node_whose_lease_ends_at_the_time_of_the_read_has_lapsed() {
    let shown = first_node_of(listed(vec![leased_until(NOW, Some((3, 2)))])).await;

    assert_eq!(shown["health"], "lapsed");
    assert_eq!(shown["connections"], 3);
    assert_eq!(shown["sessions"], 2);
}

#[tokio::test]
async fn a_node_that_published_that_it_drains_says_so() {
    let mut draining = leased_until(NOW + 1, Some((3, 2)));
    draining.counts = draining.counts.map(|counts| NodeCounts {
        draining: true,
        ..counts
    });

    let shown = first_node_of(listed(vec![draining])).await;

    assert_eq!(shown["draining"], true);
}

#[tokio::test]
async fn a_node_record_without_counts_shows_no_count_and_never_zero() {
    let shown = first_node_of(listed(vec![leased_until(NOW + 1, None)])).await;

    assert_eq!(shown["health"], "alive");
    assert_eq!(shown.get("connections"), None, "{shown}");
    assert_eq!(shown.get("sessions"), None, "{shown}");
    assert_eq!(shown.get("draining"), None, "{shown}");
}

#[tokio::test]
async fn a_node_record_without_a_lease_end_shows_no_health() {
    let shown = first_node_of(listed(vec![node()])).await;

    assert_eq!(shown.get("health"), None, "{shown}");
    assert_eq!(shown.get("leaseEndsAtUnixUs"), None, "{shown}");
}

#[tokio::test]
async fn the_counts_of_two_renewals_are_each_shown_as_they_were_read() {
    let reads = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counted = Arc::clone(&reads);
    let (app, _queries) = listing(move || {
        let read = counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(listed(vec![leased_until(
            NOW + 1,
            Some((3 + u64::from(read) * 4, u64::from(read))),
        )]))
    });

    let (_status, first) = get_json(app.clone(), PATH, &viewer_token()).await;
    let (_status, second) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(
        (
            first["items"][0]["connections"].clone(),
            first["items"][0]["sessions"].clone()
        ),
        (json!(3), json!(0))
    );
    assert_eq!(
        (
            second["items"][0]["connections"].clone(),
            second["items"][0]["sessions"].clone()
        ),
        (json!(7), json!(1))
    );
}
