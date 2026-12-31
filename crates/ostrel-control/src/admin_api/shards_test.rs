use axum::http::StatusCode;
use ostrel_core::membership_listing::ShardInfo;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, roleless_token, scripted_read, unreachable_reads, viewer_token,
};

const PATH: &str = "/api/v1/shards";

fn shard(index: u16, first_slot: u16, last_slot: u16, reachable: bool) -> ShardInfo {
    ShardInfo {
        shard: index,
        endpoint: format!("redis-{index}:6379"),
        first_slot,
        last_slot,
        reachable,
        home: index == 0,
    }
}

fn listing(
    answer: impl Fn() -> Result<Vec<ShardInfo>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<()>) {
    let (shards, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            shards,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn each_shard_is_shown_with_its_endpoint_its_slots_and_its_health_in_the_order_of_the_shards()
{
    let (app, queries) = listing(|| Ok(vec![shard(0, 0, 511, true), shard(1, 512, 1023, false)]));

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"items": [
            {"shard": 0, "endpoint": "redis-0:6379", "firstSlot": 0, "lastSlot": 511, "health": "reachable", "home": true},
            {"shard": 1, "endpoint": "redis-1:6379", "firstSlot": 512, "lastSlot": 1023, "health": "unreachable", "home": false},
        ]})
    );
    assert_eq!(queries.received().len(), 1);
}

#[tokio::test]
async fn a_caller_without_a_role_is_refused_and_nothing_is_read() {
    let (app, queries) = listing(|| Ok(Vec::new()));

    let (status, _body) = get_json(app, PATH, &roleless_token()).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received().len(), 0);
}

#[tokio::test]
async fn a_parameter_the_route_does_not_take_is_refused_and_nothing_is_read() {
    let (app, queries) = listing(|| Ok(Vec::new()));

    let (status, body) = get_json(app, &format!("{PATH}?limit=3"), &viewer_token()).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "the query has an unknown parameter `limit`");
    assert_eq!(queries.received().len(), 0);
}

#[tokio::test]
async fn a_read_that_cannot_be_answered_is_a_problem_of_its_kind() {
    for (error, expected) in [
        (
            ReadError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            ReadError::Internal("the shards could not be read".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let (app, _queries) = listing(move || Err(error.clone()));

        let (status, _body) = get_json(app, PATH, &viewer_token()).await;

        assert_eq!(status, expected);
    }
}
