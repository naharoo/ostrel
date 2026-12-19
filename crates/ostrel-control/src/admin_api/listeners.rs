//! `GET /listeners`: the data-plane Listeners of the node's config.
//!
//! Every field of a Listener is named in the destructuring of its serialiser, so a field added to it does not
//! compile until it is shown or deliberately left out. The certificate and key files of its TLS are left out,
//! and only whether it has TLS is shown.

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_config::ListenerConfig;
use ostrel_core::audit::{Cursor, Page};
use serde::Serialize;

use super::AdminApiState;
use super::query::{Query, QueryError};
use super::response;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListenerBody {
    name: String,
    kind: &'static str,
    bind: String,
    expose: Vec<String>,
    require_client_auth: bool,
    accept_user_auth: bool,
    tls: bool,
}

#[derive(Serialize)]
struct ListenersPage {
    items: Vec<ListenerBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

impl From<ListenerConfig> for ListenerBody {
    fn from(listener: ListenerConfig) -> Self {
        let ListenerConfig {
            name,
            kind,
            bind,
            tls,
            expose,
            require_client_auth,
            accept_user_auth,
            serve_oauth: _,
            max_connections: _,
            max_concurrent_streams_per_connection: _,
            max_streams_per_user: _,
            keepalive: _,
            trusted_proxies: _,
            max_message_bytes: _,
            http: _,
        } = listener;
        Self {
            name,
            kind: kind.name(),
            bind: bind.to_string(),
            expose,
            require_client_auth,
            accept_user_auth,
            tls: tls.is_some(),
        }
    }
}

fn parse(uri: &Uri) -> Result<Page, QueryError> {
    Query::parse(uri, &[])?.page()
}

pub(super) async fn listeners(state: &AdminApiState, uri: &Uri) -> Response {
    let page = match parse(uri) {
        Ok(page) => page,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    match state.reads.listeners.read(page).await {
        Ok(page) => Json(ListenersPage {
            items: page.items.into_iter().map(ListenerBody::from).collect(),
            next: page.next.as_ref().map(Cursor::to_string),
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
