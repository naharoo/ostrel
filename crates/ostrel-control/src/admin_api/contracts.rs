//! `GET /contracts` and `GET /contracts/{pkg}`: the latest revision of each contract the node holds.
//!
//! The summary of a revision is shared with the routes of its history, so a revision looks the same wherever
//! it is shown.

use axum::Json;
use axum::extract::Request;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::audit::{Cursor, Page};
use ostrel_core::contract_listing::{ContractOp, ContractView};
use ostrel_gateway_proto::identifiers::ContractPackage;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use serde::Serialize;

use super::AdminApiState;
use super::path;
use super::query::{Query, QueryError};
use super::response;

pub(super) const NO_SUCH_CONTRACT: &str = "no contract has this package";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ContractBody {
    package: String,
    revision: u32,
    content_hash: String,
    pushed_by: String,
    pushed_at_unix_us: i64,
    forced: bool,
    op_count: usize,
    deprecated_op_count: usize,
}

#[derive(Serialize)]
pub(super) struct ContractDetailBody {
    #[serde(flatten)]
    summary: ContractBody,
    ops: Vec<ContractOpBody>,
    /// The source of the revision, where it could be printed.
    #[serde(skip_serializing_if = "Option::is_none")]
    proto: Option<String>,
}

#[derive(Serialize)]
struct ContractOpBody {
    op: String,
    pattern: &'static str,
    deprecated: bool,
    valid: bool,
}

#[derive(Serialize)]
struct ContractsPage {
    items: Vec<ContractBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

impl From<&ContractView> for ContractBody {
    fn from(view: &ContractView) -> Self {
        let ContractView {
            package,
            revision,
            content_hash,
            pushed_by,
            pushed_at,
            forced,
            ops,
            proto: _,
        } = view;
        Self {
            package: package.to_string(),
            revision: revision.get(),
            content_hash: content_hash.clone(),
            pushed_by: pushed_by.clone(),
            pushed_at_unix_us: pushed_at.unix_micros(),
            forced: *forced,
            op_count: ops.len(),
            deprecated_op_count: ops.iter().filter(|op| op.deprecated).count(),
        }
    }
}

impl From<&ContractOp> for ContractOpBody {
    fn from(op: &ContractOp) -> Self {
        let ContractOp {
            id,
            pattern,
            deprecated,
            valid,
        } = op;
        Self {
            op: id.to_string(),
            pattern: ExchangePattern::as_str_name(pattern),
            deprecated: *deprecated,
            valid: *valid,
        }
    }
}

impl From<&ContractView> for ContractDetailBody {
    fn from(view: &ContractView) -> Self {
        Self {
            summary: ContractBody::from(view),
            ops: view.ops.iter().map(ContractOpBody::from).collect(),
            proto: view.proto.clone(),
        }
    }
}

fn page_of(uri: &Uri) -> Result<Page, QueryError> {
    Query::parse(uri, &[])?.page()
}

pub(super) async fn contracts(state: &AdminApiState, uri: &Uri) -> Response {
    let page = match page_of(uri) {
        Ok(page) => page,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    match state.reads.contracts.read(page).await {
        Ok(page) => Json(ContractsPage {
            items: page.items.iter().map(ContractBody::from).collect(),
            next: page.next.as_ref().map(Cursor::to_string),
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}

/// The package a request's path names, if it names one.
pub(super) fn package_of(path: &str) -> Option<ContractPackage> {
    path.parse().ok()
}

pub(super) async fn contract_detail(state: &AdminApiState, request: Request) -> Response {
    let Some(package) = path::params::<String>(request)
        .await
        .and_then(|text| package_of(&text))
    else {
        return response::missing(NO_SUCH_CONTRACT).into_response();
    };
    match state.reads.contract.read(package).await {
        Ok(Some(view)) => Json(ContractDetailBody::from(&view)).into_response(),
        Ok(None) => response::missing(NO_SUCH_CONTRACT).into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
