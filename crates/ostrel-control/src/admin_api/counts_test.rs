//! `GET /counts`: the cluster's current counts and the instant they were read, and nothing over time.

use std::collections::BTreeMap;

use axum::Router;
use axum::http::StatusCode;
use ostrel_core::live_counts::{ClusterCounts, LiveCounts, QueueGroup};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_values::Ts;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, roleless_token, scripted_read, unreachable_reads, viewer_token,
};

const PATH: &str = "/api/v1/counts";

fn op(text: &str) -> OpId {
    text.parse().unwrap()
}

fn group(text: &str) -> GroupName {
    text.parse().unwrap()
}

fn live() -> LiveCounts {
    LiveCounts {
        sampled_at: Ts::try_from(1_800_000_000_500_000).unwrap(),
        counts: ClusterCounts {
            calls_in_flight: BTreeMap::from([
                (op("acme.orders.v1.Orders/Create"), 3),
                (op("acme.orders.v1.Orders/Ship"), 1),
            ]),
            queue_depth: BTreeMap::from([
                (
                    (
                        op("acme.orders.v1.Orders/Create"),
                        QueueGroup::Group(group("blue")),
                    ),
                    2,
                ),
                (
                    (op("acme.orders.v1.Orders/Create"), QueueGroup::Unassigned),
                    5,
                ),
            ]),
            registrations: BTreeMap::from([(
                (op("acme.orders.v1.Orders/Create"), group("blue")),
                4,
            )]),
            free_credits: BTreeMap::from([(
                (op("acme.orders.v1.Orders/Create"), group("blue")),
                0,
            )]),
        },
    }
}

fn counting(
    answer: impl Fn() -> Result<LiveCounts, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<()>) {
    let (counts, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            counts,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn the_counts_are_listed_by_op_and_group_with_totals_and_the_instant() {
    let (app, queries) = counting(|| Ok(live()));

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "sampledAtUnixUs": 1_800_000_000_500_000_i64,
            "totals": {"callsInFlight": 4, "queueDepth": 7, "registrations": 4, "freeCredits": 0},
            "callsInFlight": [
                {"op": "acme.orders.v1.Orders/Create", "count": 3},
                {"op": "acme.orders.v1.Orders/Ship", "count": 1},
            ],
            "queueDepth": [
                {"op": "acme.orders.v1.Orders/Create", "group": "*", "count": 5},
                {"op": "acme.orders.v1.Orders/Create", "group": "blue", "count": 2},
            ],
            "registrations": [{"op": "acme.orders.v1.Orders/Create", "group": "blue", "count": 4}],
            "freeCredits": [{"op": "acme.orders.v1.Orders/Create", "group": "blue", "count": 0}],
        })
    );
    assert_eq!(queries.received().len(), 1);
}

#[tokio::test]
async fn a_cluster_with_nothing_in_it_has_empty_lists_and_zero_totals() {
    let (app, _queries) = counting(|| {
        Ok(LiveCounts {
            sampled_at: Ts::try_from(1_800_000_000_000_000).unwrap(),
            counts: ClusterCounts::default(),
        })
    });

    let (_status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(
        body["totals"],
        json!({"callsInFlight": 0, "queueDepth": 0, "registrations": 0, "freeCredits": 0})
    );
    assert_eq!(body["callsInFlight"], json!([]));
}

#[tokio::test]
async fn the_answer_holds_no_series_over_time() {
    let (app, _queries) = counting(|| Ok(live()));

    let (_status, body) = get_json(app, PATH, &viewer_token()).await;

    let members: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert_eq!(
        members,
        [
            "callsInFlight",
            "freeCredits",
            "queueDepth",
            "registrations",
            "sampledAtUnixUs",
            "totals"
        ]
    );
}

#[tokio::test]
async fn a_token_that_grants_no_role_reads_nothing() {
    let (app, queries) = counting(|| Ok(live()));

    let (status, _body) = get_json(app, PATH, &roleless_token()).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received().len(), 0);
}

#[tokio::test]
async fn a_backend_that_cannot_count_is_a_problem_by_what_failed() {
    let (app, _queries) = counting(|| {
        Err(ReadError::Unavailable(
            "the Backend did not answer".to_owned(),
        ))
    });

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["detail"], "the Backend did not answer");
}

#[tokio::test]
async fn a_query_parameter_is_refused() {
    let (app, queries) = counting(|| Ok(live()));

    let (status, _body) = get_json(app, "/api/v1/counts?op=x", &viewer_token()).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(queries.received().len(), 0);
}
