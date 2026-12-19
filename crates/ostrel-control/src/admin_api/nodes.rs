//! `GET /nodes`: the nodes the Backend lists.
//!
//! Every field of a node is named in the destructuring of its serialiser, so a field added to it does not
//! compile until it is shown or deliberately left out. A node's health is the reader's, from its lease; its
//! connections and sessions are what it published, and absent when it published none, never zero.

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::audit::{Cursor, Page};
use ostrel_core::membership_listing::{NodeInfo, NodesAt};
use ostrel_gateway_proto::identifiers::Ts;
use serde::Serialize;

use super::AdminApiState;
use super::query::{Query, QueryError};
use super::response;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NodeBody {
    node_id: String,
    version: String,
    started_at_unix_us: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    health: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lease_ends_at_unix_us: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    connections: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sessions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    draining: Option<bool>,
}

#[derive(Serialize)]
struct NodesPage {
    items: Vec<NodeBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

/// A node is alive while its lease has not ended at the Backend time of the read, and has lapsed once it has; a
/// record that names no end of lease shows no health.
fn health(lease_ends_at: Option<Ts>, at: Ts) -> Option<&'static str> {
    lease_ends_at.map(|ends| if ends > at { "alive" } else { "lapsed" })
}

impl NodeBody {
    fn of(info: NodeInfo, at: Ts) -> Self {
        let NodeInfo {
            node_id,
            version,
            started_at,
            counts,
            lease_ends_at,
        } = info;
        Self {
            node_id: node_id.to_string(),
            version,
            started_at_unix_us: started_at.unix_micros(),
            health: health(lease_ends_at, at),
            lease_ends_at_unix_us: lease_ends_at.map(Ts::unix_micros),
            connections: counts.map(|counts| counts.connections),
            sessions: counts.map(|counts| counts.sessions),
            draining: counts.map(|counts| counts.draining),
        }
    }
}

fn parse(uri: &Uri) -> Result<Page, QueryError> {
    Query::parse(uri, &[])?.page()
}

pub(super) async fn nodes(state: &AdminApiState, uri: &Uri) -> Response {
    let page = match parse(uri) {
        Ok(page) => page,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    match state.reads.nodes.read(page).await {
        Ok(NodesAt { at, nodes: page }) => Json(NodesPage {
            items: page
                .items
                .into_iter()
                .map(|info| NodeBody::of(info, at))
                .collect(),
            next: page.next.as_ref().map(Cursor::to_string),
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
