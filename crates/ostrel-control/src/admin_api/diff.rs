//! `GET /contracts/{pkg}/revisions/{n}/diff?against={m}`: what differs between revision `m` and revision `n`.
//!
//! The breaking changes run from `against` to the revision of the path, as a push of the revision of the path
//! over `against` would be checked. The answer names both numbers so that no reader has to remember which is
//! which.

use axum::Json;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use ostrel_core::contract_diff::{BreakingEntry, RevisionDiff};
use ostrel_core::contract_listing::RevisionNumber;
use ostrel_registry::structural_diff::StructuralChange;
use serde::Serialize;

use super::AdminApiState;
use super::query::{Query, QueryError};
use super::response;
use super::revisions::revision_of;

const NO_SUCH_REVISION: &str = "no revision has this number";

#[derive(Serialize)]
struct BreakingBody {
    rule: &'static str,
    path: String,
    detail: String,
}

#[derive(Serialize)]
struct StructuralBody {
    element: &'static str,
    name: String,
    change: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

#[derive(Serialize)]
struct DiffBody {
    package: String,
    revision: u32,
    against: u32,
    compatible: bool,
    breaking: Vec<BreakingBody>,
    structural: Vec<StructuralBody>,
}

impl From<&BreakingEntry> for BreakingBody {
    fn from(entry: &BreakingEntry) -> Self {
        let BreakingEntry { rule, path, detail } = entry;
        Self {
            rule,
            path: path.clone(),
            detail: detail.clone(),
        }
    }
}

impl From<&StructuralChange> for StructuralBody {
    fn from(change: &StructuralChange) -> Self {
        let StructuralChange {
            element,
            name,
            change,
            detail,
        } = change;
        Self {
            element: element.name(),
            name: name.clone(),
            change: change.name(),
            detail: detail.clone(),
        }
    }
}

fn against(request: &Request) -> Result<RevisionNumber, QueryError> {
    let query = Query::parse(request.uri(), &["against"])?;
    query.refuse_paging()?;
    query
        .required("against")?
        .parse::<u32>()
        .ok()
        .and_then(|number| RevisionNumber::try_from(number).ok())
        .ok_or(QueryError::InvalidAgainst)
}

pub(super) async fn diff(state: &AdminApiState, request: Request) -> Response {
    let against = match against(&request) {
        Ok(against) => against,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    let Some((package, revision)) = revision_of(request).await else {
        return response::missing(NO_SUCH_REVISION).into_response();
    };
    match state
        .reads
        .diff
        .read((package.clone(), revision, against))
        .await
    {
        Ok(Some(diff)) => Json(body(&package.to_string(), &diff)).into_response(),
        Ok(None) => response::missing(NO_SUCH_REVISION).into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}

fn body(package: &str, diff: &RevisionDiff) -> DiffBody {
    DiffBody {
        package: package.to_owned(),
        revision: diff.new.get(),
        against: diff.old.get(),
        compatible: diff.breaking.is_empty(),
        breaking: diff.breaking.iter().map(BreakingBody::from).collect(),
        structural: diff
            .structural
            .changes()
            .iter()
            .map(StructuralBody::from)
            .collect(),
    }
}
