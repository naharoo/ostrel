//! `DELETE /registrations/{reg_id}`: an operator's forced removal of one registration.
//!
//! The removal does not stick: the Session that held the registration learns at its next heartbeat and may
//! register again.

use axum::Json;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use ostrel_proto::identifiers::RegId;
use serde::Serialize;

use super::writes::RemovedRegistration;
use super::{AdminApiState, Caller, audit, path, response};

const NO_SUCH_REGISTRATION: &str = "no registration has this id";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemovedBody {
    reg_id: String,
    client_id: String,
    group: String,
    ops: Vec<String>,
}

impl From<RemovedRegistration> for RemovedBody {
    fn from(removed: RemovedRegistration) -> Self {
        let RemovedRegistration {
            reg_id,
            client_id,
            group,
            ops,
        } = removed;
        Self {
            reg_id: reg_id.to_string(),
            client_id,
            group,
            ops,
        }
    }
}

fn refused(
    state: &AdminApiState,
    caller: &Caller,
    target: &str,
    answer: Response,
    detail: &str,
) -> Response {
    audit::record_registration_removal_refused(&state.audit, &caller.actor, target, detail);
    answer
}

pub(super) async fn remove_registration(
    state: &AdminApiState,
    caller: &Caller,
    request: Request,
) -> Response {
    let named = path::params::<String>(request).await.unwrap_or_default();
    let Ok(reg_id) = named.parse::<RegId>() else {
        return refused(
            state,
            caller,
            &named,
            response::missing(NO_SUCH_REGISTRATION).into_response(),
            NO_SUCH_REGISTRATION,
        );
    };
    match state.writes.remove_registration.make(reg_id).await {
        Ok(Some(removed)) => {
            audit::record_registration_removed(
                &state.audit,
                &caller.actor,
                &named,
                &removed.client_id,
                &removed.group,
                &removed.ops,
            );
            Json(RemovedBody::from(removed)).into_response()
        }
        Ok(None) => refused(
            state,
            caller,
            &named,
            response::missing(NO_SUCH_REGISTRATION).into_response(),
            NO_SUCH_REGISTRATION,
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
