//! `GET /contracts/{pkg}/revisions` and `GET /contracts/{pkg}/revisions/{n}`: the history of a contract and one
//! stored revision of it.
//!
//! Only the fields of a revision's metadata the history needs are shown; the summary a push wrote of its own
//! changes is not, and is named in the destructuring so a field added to the metadata does not compile until it
//! is shown or deliberately left out.

use axum::Json;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use ostrel_core::audit::Cursor;
use ostrel_core::contract_listing::{RevisionMeta, RevisionNumber};
use ostrel_gateway_proto::identifiers::ContractPackage;
use serde::Serialize;

use super::AdminApiState;
use super::contracts::{ContractDetailBody, NO_SUCH_CONTRACT, package_of};
use super::path;
use super::query::Query;
use super::response;

const NO_SUCH_REVISION: &str = "no revision has this number";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevisionBody {
    revision: u32,
    content_hash: String,
    pushed_by: String,
    pushed_at_unix_us: i64,
    forced: bool,
}

#[derive(Serialize)]
struct RevisionsPage {
    items: Vec<RevisionBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

impl From<&RevisionMeta> for RevisionBody {
    fn from(meta: &RevisionMeta) -> Self {
        let RevisionMeta {
            package: _,
            revision,
            content_hash,
            pushed_by,
            pushed_at,
            forced,
            change_summary: _,
        } = meta;
        Self {
            revision: revision.get(),
            content_hash: content_hash.as_str().to_owned(),
            pushed_by: pushed_by.clone(),
            pushed_at_unix_us: pushed_at.unix_micros(),
            forced: *forced,
        }
    }
}

pub(super) async fn revisions(state: &AdminApiState, request: Request) -> Response {
    let page = match Query::parse(request.uri(), &[]).and_then(|query| query.page()) {
        Ok(page) => page,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    let Some(package) = path::params::<String>(request)
        .await
        .and_then(|text| package_of(&text))
    else {
        return response::missing(NO_SUCH_CONTRACT).into_response();
    };
    match state.reads.revisions.read((package, page)).await {
        Ok(Some(page)) => Json(RevisionsPage {
            items: page.items.iter().map(RevisionBody::from).collect(),
            next: page.next.as_ref().map(Cursor::to_string),
        })
        .into_response(),
        Ok(None) => response::missing(NO_SUCH_CONTRACT).into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}

/// The package and revision number a request's path names, if it names both.
pub(super) async fn revision_of(request: Request) -> Option<(ContractPackage, RevisionNumber)> {
    let (package, number) = path::params::<(String, String)>(request).await?;
    let number = number
        .parse::<u32>()
        .ok()
        .and_then(|number| RevisionNumber::try_from(number).ok())?;
    Some((package_of(&package)?, number))
}

pub(super) async fn revision_detail(state: &AdminApiState, request: Request) -> Response {
    let Some(key) = revision_of(request).await else {
        return response::missing(NO_SUCH_REVISION).into_response();
    };
    match state.reads.revision.read(key).await {
        Ok(Some(view)) => Json(ContractDetailBody::from(&view)).into_response(),
        Ok(None) => response::missing(NO_SUCH_REVISION).into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
