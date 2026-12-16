//! `GET /clients`: the Clients of the client registry.
//!
//! A Client is shown as its summary, which holds the names of its methods and no hash, key or URL of them, and
//! every field of the summary is named in the destructuring of the serialiser, so a field added to it does not
//! compile until it is shown or deliberately left out.

use std::collections::BTreeMap;

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_auth::client::{ClientAuthMethod, ClientSummary};
use ostrel_core::audit::{Cursor, Page};
use serde::Serialize;

use super::AdminApiState;
use super::query::{Query, QueryError};
use super::response;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClientBody {
    client_id: String,
    enabled: bool,
    labels: BTreeMap<String, String>,
    methods: Vec<String>,
}

#[derive(Serialize)]
struct ClientsPage {
    items: Vec<ClientBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

fn method_name(method: ClientAuthMethod) -> String {
    match method {
        ClientAuthMethod::ClientSecret => "client_secret".to_owned(),
        ClientAuthMethod::PrivateKeyJwt => "private_key_jwt".to_owned(),
        ClientAuthMethod::Federation { entry } => format!("federation:{entry}"),
    }
}

impl From<ClientSummary> for ClientBody {
    fn from(summary: ClientSummary) -> Self {
        let ClientSummary {
            id,
            enabled,
            labels,
            methods,
        } = summary;
        Self {
            client_id: id,
            enabled,
            labels,
            methods: methods.into_iter().map(method_name).collect(),
        }
    }
}

fn parse(uri: &Uri) -> Result<Page, QueryError> {
    Query::parse(uri, &[])?.page()
}

pub(super) async fn clients(state: &AdminApiState, uri: &Uri) -> Response {
    let page = match parse(uri) {
        Ok(page) => page,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    match state.reads.clients.read(page).await {
        Ok(page) => Json(ClientsPage {
            items: page.items.into_iter().map(ClientBody::from).collect(),
            next: page.next.as_ref().map(Cursor::to_string),
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
