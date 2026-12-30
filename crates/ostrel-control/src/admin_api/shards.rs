//! `GET /shards`: the shards of the Backend, each with its endpoint, its slots and whether it answered the last probe.

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::membership_listing::ShardInfo;
use serde::Serialize;

use super::AdminApiState;
use super::query::Query;
use super::response;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShardBody {
    shard: u16,
    endpoint: String,
    first_slot: u16,
    last_slot: u16,
    health: &'static str,
    home: bool,
}

#[derive(Serialize)]
struct ShardsBody {
    items: Vec<ShardBody>,
}

impl From<ShardInfo> for ShardBody {
    fn from(info: ShardInfo) -> Self {
        let ShardInfo {
            shard,
            endpoint,
            first_slot,
            last_slot,
            reachable,
            home,
        } = info;
        Self {
            shard,
            endpoint,
            first_slot,
            last_slot,
            health: if reachable {
                "reachable"
            } else {
                "unreachable"
            },
            home,
        }
    }
}

pub(super) async fn shards(state: &AdminApiState, uri: &Uri) -> Response {
    if let Err(error) = Query::parse(uri, &[]).and_then(|query| query.refuse_paging()) {
        return response::query_problem(&error).into_response();
    }
    match state.reads.shards.read(()).await {
        Ok(shards) => Json(ShardsBody {
            items: shards.into_iter().map(ShardBody::from).collect(),
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
