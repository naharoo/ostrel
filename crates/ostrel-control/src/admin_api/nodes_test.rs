use std::num::NonZeroU32;

use axum::http::StatusCode;
use ostrel_core::audit::{Cursor, Page, Paged};
use ostrel_core::membership_listing::NodeInfo;
use ostrel_proto::identifiers::Ts;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, roleless_token, scripted_read, unreachable_reads, viewer_token,
};

const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const PATH: &str = "/api/v1/nodes";

fn node() -> NodeInfo {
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

fn nothing() -> Paged<NodeInfo> {
    Paged {
        items: Vec::new(),
        next: None,
    }
}

fn listing(
    answer: impl Fn() -> Result<Paged<NodeInfo>, ReadError> + Send + Sync + 'static,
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
        Ok(Paged {
            items: vec![node()],
            next: Some(Cursor::try_from(NODE).unwrap()),
        })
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
