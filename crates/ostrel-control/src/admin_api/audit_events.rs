//! `GET /audit`: the stored audit records.

use std::collections::BTreeMap;

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::audit::{AuditFilter, AuditRecord};
use serde::Serialize;

use super::AdminApiState;
use super::query::{Query, QueryError};
use super::response;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuditEventBody {
    id: String,
    at_unix_us: i64,
    actor: ActorBody,
    action: String,
    target: String,
    details: BTreeMap<String, String>,
    outcome: String,
    trace_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActorBody {
    surface: String,
    subject: String,
    client_id: String,
    ip: String,
}

#[derive(Serialize)]
struct AuditPage {
    items: Vec<AuditEventBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

impl From<AuditRecord> for AuditEventBody {
    fn from(record: AuditRecord) -> Self {
        let AuditRecord {
            id,
            at_unix_us,
            surface,
            subject,
            client_id,
            ip,
            action,
            target,
            details,
            outcome,
            trace_id,
        } = record;
        Self {
            id,
            at_unix_us,
            actor: ActorBody {
                surface,
                subject,
                client_id,
                ip,
            },
            action,
            target,
            details: details.into_iter().collect(),
            outcome,
            trace_id,
        }
    }
}

fn parse(uri: &Uri) -> Result<(AuditFilter, ostrel_core::audit::Page), QueryError> {
    let query = Query::parse(uri, &["action", "since"])?;
    let filter = AuditFilter {
        action: query.filter("action")?.map(str::to_owned),
        since: query.since()?,
    };
    Ok((filter, query.page()?))
}

pub(super) async fn audit_events(state: &AdminApiState, uri: &Uri) -> Response {
    let query = match parse(uri) {
        Ok(query) => query,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    match state.reads.audit.read(query).await {
        Ok(page) => Json(AuditPage {
            items: page.items.into_iter().map(AuditEventBody::from).collect(),
            next: page.next.map(|cursor| cursor.as_str().to_owned()),
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
