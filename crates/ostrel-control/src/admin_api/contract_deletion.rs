//! `DELETE /contracts/{pkg}`: an admin's deletion of a contract and all its revisions.
//!
//! A contract is deleted only once none of its ops is in use; the ops that are in use are named in the refusal.

use std::sync::Arc;

use axum::Json;
use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use ostrel_core::audit::{AuditAction, AuditLog};
use ostrel_gateway_proto::identifiers::ContractPackage;
use serde::Serialize;

use super::audit::Actor;
use super::response::{self, ProblemResponse};
use super::writes::ContractDeletion;
use super::{AdminApiState, Caller, audit, path};

const NO_SUCH_CONTRACT: &str = "no contract has this package";
const CHANGED_TWICE: &str =
    "another push or deletion changed the contracts twice while this one ran; try again";

#[derive(Serialize)]
struct DeletedBody {
    package: String,
    revision: u32,
}

/// A conflict that names the ops that are in use.
#[derive(Serialize)]
struct InUseBody {
    #[serde(flatten)]
    problem: ProblemResponse,
    ops: Vec<String>,
}

fn conflict(detail: String) -> ProblemResponse {
    ProblemResponse::new(response::CONFLICT, "Conflict", StatusCode::CONFLICT, detail)
}

fn refused(
    state: &AdminApiState,
    caller: &Caller,
    target: &str,
    answer: Response,
    detail: &str,
) -> Response {
    unmade(&state.audit, &caller.actor, target, answer, detail)
}

fn unmade(log: &AuditLog, actor: &Actor, target: &str, answer: Response, detail: &str) -> Response {
    audit::record_contract_deletion_refused(log, actor, target, detail);
    answer
}

pub(super) async fn delete_contract(
    state: &AdminApiState,
    caller: &Caller,
    request: Request,
) -> Response {
    let named = path::params::<String>(request).await.unwrap_or_default();
    let Ok(package) = named.parse::<ContractPackage>() else {
        return refused(
            state,
            caller,
            &named,
            response::missing(NO_SUCH_CONTRACT).into_response(),
            NO_SUCH_CONTRACT,
        );
    };
    let audit = Arc::clone(&state.audit);
    let actor = caller.actor.clone();
    let write = state.writes.delete_contract.clone();
    state
        .writes
        .tasks
        .run(async move {
            match write.make(package).await {
                Ok(ContractDeletion::Deleted { revision, made }) => {
                    audit::record_contract_deleted(&audit, &actor, &named, revision, made);
                    Json(DeletedBody {
                        package: named,
                        revision,
                    })
                    .into_response()
                }
                Ok(ContractDeletion::NotFound) => unmade(
                    &audit,
                    &actor,
                    &named,
                    response::missing(NO_SUCH_CONTRACT).into_response(),
                    NO_SUCH_CONTRACT,
                ),
                Ok(ContractDeletion::InUse(ops)) => {
                    let detail = format!("the contract's ops are in use: {}", ops.join(", "));
                    let mut answer = (
                        StatusCode::CONFLICT,
                        Json(InUseBody {
                            problem: conflict(detail.clone()),
                            ops,
                        }),
                    )
                        .into_response();
                    answer.headers_mut().insert(
                        CONTENT_TYPE,
                        HeaderValue::from_static(response::PROBLEM_JSON),
                    );
                    unmade(&audit, &actor, &named, answer, &detail)
                }
                Ok(ContractDeletion::Conflict) => unmade(
                    &audit,
                    &actor,
                    &named,
                    conflict(CHANGED_TWICE.to_owned()).into_response(),
                    CHANGED_TWICE,
                ),
                Err(error) => {
                    audit::record_failed_write(
                        &audit,
                        AuditAction::ContractDeleted,
                        &actor,
                        &named,
                        &error,
                    );
                    response::write_problem(&error).into_response()
                }
            }
        })
        .await
}
