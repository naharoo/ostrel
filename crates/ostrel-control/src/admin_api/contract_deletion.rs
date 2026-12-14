//! `DELETE /contracts/{pkg}`: an admin's deletion of a contract and all its revisions.
//!
//! A contract is deleted only once none of its ops is in use; the ops that are in use are named in the refusal.

use axum::Json;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ostrel_proto::identifiers::ContractPackage;
use serde::Serialize;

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
    audit::record_contract_deletion_refused(&state.audit, &caller.actor, target, detail);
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
    match state.writes.delete_contract.make(package).await {
        Ok(ContractDeletion::Deleted { revision }) => {
            audit::record_contract_deleted(&state.audit, &caller.actor, &named, revision);
            Json(DeletedBody {
                package: named,
                revision,
            })
            .into_response()
        }
        Ok(ContractDeletion::NotFound) => refused(
            state,
            caller,
            &named,
            response::missing(NO_SUCH_CONTRACT).into_response(),
            NO_SUCH_CONTRACT,
        ),
        Ok(ContractDeletion::InUse(ops)) => {
            let detail = format!("the contract's ops are in use: {}", ops.join(", "));
            let answer = Json(InUseBody {
                problem: conflict(detail.clone()),
                ops,
            });
            refused(
                state,
                caller,
                &named,
                (StatusCode::CONFLICT, answer).into_response(),
                &detail,
            )
        }
        Ok(ContractDeletion::Conflict) => refused(
            state,
            caller,
            &named,
            conflict(CHANGED_TWICE.to_owned()).into_response(),
            CHANGED_TWICE,
        ),
        Err(error) => refused(
            state,
            caller,
            &named,
            response::write_problem(&error).into_response(),
            &error.to_string(),
        ),
    }
}
