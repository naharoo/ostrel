//! `GET /nodes`: the nodes the Backend lists.
//!
//! Every field of a node is named in the destructuring of its serialiser, so a field added to it does not
//! compile until it is shown or deliberately left out. A node's health, connections and sessions are not
//! shown: the Backend holds none of them.

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::audit::{Cursor, Page};
use ostrel_core::membership_listing::{NodeInfo, NodesAt};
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
}

#[derive(Serialize)]
struct NodesPage {
    items: Vec<NodeBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

impl From<NodeInfo> for NodeBody {
    fn from(info: NodeInfo) -> Self {
        let NodeInfo {
            node_id,
            version,
            started_at,
            counts: _,
            lease_ends_at: _,
        } = info;
        Self {
            node_id: node_id.to_string(),
            version,
            started_at_unix_us: started_at.unix_micros(),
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
        Ok(NodesAt { at: _, nodes: page }) => Json(NodesPage {
            items: page.items.into_iter().map(NodeBody::from).collect(),
            next: page.next.as_ref().map(Cursor::to_string),
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
