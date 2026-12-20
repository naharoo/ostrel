//! `GET /registrations`: the live registrations of Responders.
//!
//! Every field of a registration is named in the destructuring of its serialiser, so a field added to it does
//! not compile until it is shown or deliberately left out. The Session of a registration is left out: it
//! identifies a connection, which no listing needs.

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::audit::Cursor;
use ostrel_core::membership_listing::{RegFilter, Registration, RegistrationInfo};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_values::NodeId;
use serde::Serialize;

use super::AdminApiState;
use super::query::{Query, QueryError};
use super::response;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RegistrationBody {
    reg_id: String,
    client_id: String,
    node_id: String,
    group: String,
    ops: Vec<String>,
    capacity: u32,
    advertised_credits: u32,
    labels: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sdk: Option<String>,
    lease_ttl_us: u64,
    lease_expires_at_unix_us: i64,
}

#[derive(Serialize)]
struct RegistrationsPage {
    items: Vec<RegistrationBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

impl From<RegistrationInfo> for RegistrationBody {
    fn from(info: RegistrationInfo) -> Self {
        let RegistrationInfo {
            registration,
            advertised_credits,
            expires_at,
        } = info;
        let Registration {
            reg_id,
            client_id,
            session_id: _,
            node_id,
            group,
            ops,
            capacity,
            labels,
            lease_ttl,
            sdk,
        } = registration;
        Self {
            reg_id: reg_id.to_string(),
            client_id,
            node_id: node_id.to_string(),
            group: group.to_string(),
            ops: ops.iter().map(ToString::to_string).collect(),
            capacity,
            advertised_credits,
            labels,
            sdk,
            lease_ttl_us: u64::try_from(lease_ttl.as_micros()).unwrap_or(u64::MAX),
            lease_expires_at_unix_us: expires_at.unix_micros(),
        }
    }
}

fn parse(uri: &Uri) -> Result<(RegFilter, ostrel_core::audit::Page), QueryError> {
    let query = Query::parse(uri, &["op", "group", "node"])?;
    let filter = RegFilter {
        op: query
            .filter("op")?
            .map(|text| {
                text.parse::<OpId>()
                    .map_err(|error| QueryError::InvalidOp(error.to_string()))
            })
            .transpose()?,
        group: query
            .filter("group")?
            .map(|text| {
                text.parse::<GroupName>()
                    .map_err(|error| QueryError::InvalidGroup(error.to_string()))
            })
            .transpose()?,
        node: query
            .filter("node")?
            .map(|text| {
                text.parse::<NodeId>()
                    .map_err(|error| QueryError::InvalidNode(error.to_string()))
            })
            .transpose()?,
    };
    Ok((filter, query.page()?))
}

pub(super) async fn registrations(state: &AdminApiState, uri: &Uri) -> Response {
    let query = match parse(uri) {
        Ok(query) => query,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    match state.reads.registrations.read(query).await {
        Ok(page) => Json(RegistrationsPage {
            items: page.items.into_iter().map(RegistrationBody::from).collect(),
            next: page.next.as_ref().map(Cursor::to_string),
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
