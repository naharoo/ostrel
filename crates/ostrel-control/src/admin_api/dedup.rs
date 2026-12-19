//! `GET /dedup?op=&scope=&key=`: the Dedup Record of one idempotency key.
//!
//! Every field of a record is named in the destructuring of its serialiser, so a field added to it does not
//! compile until it is shown or deliberately left out. The request hash is left out, and the record holds no
//! payload and no result.

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::call_listing::{DedupRecord, DedupRecordState};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_values::Ts;
use serde::Serialize;

use super::AdminApiState;
use super::query::{Query, QueryError};
use super::response;

const NO_SUCH_RECORD: &str = "no dedup record has this op, scope and key";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DedupBody {
    call_id: String,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    cached: Option<bool>,
    admitted_at_unix_us: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at_unix_us: Option<i64>,
}

impl From<DedupRecord> for DedupBody {
    fn from(record: DedupRecord) -> Self {
        let DedupRecord {
            call_id,
            request_hash: _,
            state,
            admitted_at,
            expires_at,
        } = record;
        let (state, cached) = match state {
            DedupRecordState::InFlight => ("IN_FLIGHT", None),
            DedupRecordState::Completed { cached } => ("COMPLETED", Some(cached)),
        };
        Self {
            call_id: call_id.to_string(),
            state,
            cached,
            admitted_at_unix_us: admitted_at.unix_micros(),
            expires_at_unix_us: expires_at.map(Ts::unix_micros),
        }
    }
}

fn parse(uri: &Uri) -> Result<(OpId, String, String), QueryError> {
    let query = Query::parse(uri, &["op", "scope", "key"])?;
    let op = query
        .required("op")?
        .parse::<OpId>()
        .map_err(|error| QueryError::InvalidOp(error.to_string()))?;
    let scope = query.required("scope")?.to_owned();
    let key = query.required("key")?.to_owned();
    query.refuse_paging()?;
    Ok((op, scope, key))
}

pub(super) async fn dedup(state: &AdminApiState, uri: &Uri) -> Response {
    let query = match parse(uri) {
        Ok(query) => query,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    match state.reads.dedup.read(query).await {
        Ok(Some(record)) => Json(DedupBody::from(record)).into_response(),
        Ok(None) => response::missing(NO_SUCH_RECORD).into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
