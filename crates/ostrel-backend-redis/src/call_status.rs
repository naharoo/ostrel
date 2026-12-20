use ostrel_backend::types::{CallStatus, StatusPolicy, UnicastStatus};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::Dispatch;
use redis::Value;

use crate::call_record::{decided_outcome, flag, progress, state};
use crate::outcomes::call_outcome;
use crate::reply::Fields;
use crate::scripts::ScriptName;

/// What the `call_status` script answered: the status, or that the call lacks the fields the status is read from and
/// is to be read as a record.
#[derive(Debug, PartialEq)]
pub(crate) enum StatusRead {
    Absent,
    Status(Box<CallStatus>),
    ReadTheRecord,
}

/// Reads the `call_status` script's reply: `absent`, `unprojected`, or `status, op, tenant, timeout_ms, encrypt, dispatch, state,
/// deadline, cancel, [progress], [outcome], [[pending outcome]], attempts, [decided]`, where an empty array is an
/// absent value and a call with no unicast branch has no pending outcome row at all.
pub(crate) fn stored_status(id: &CallId, reply: Value) -> Result<StatusRead, BackendError> {
    let call_id = id.to_string();
    let mut reply = Fields::new(ScriptName::CallStatus, reply)?;
    let tag = reply.text()?;
    match tag.as_str() {
        "absent" => {
            reply.finish()?;
            Ok(StatusRead::Absent)
        }
        "unprojected" => {
            reply.finish()?;
            Ok(StatusRead::ReadTheRecord)
        }
        "status" => {
            let op_id = reply.text()?;
            let tenant = reply.text()?;
            let timeout_ms = reply.number()?;
            let encrypt_payloads = flag(&mut reply, "whether payloads are encrypted")?;
            let dispatch = match reply.text()?.as_str() {
                "BROADCAST" => Dispatch::Broadcast,
                "" => Dispatch::Unicast,
                other => return Err(reply.unexpected_word("a dispatch", other)),
            };
            let state = state(&mut reply)?;
            let deadline = reply.ts()?;
            let cancel_requested = flag(&mut reply, "whether a cancel was requested")?;
            let progress = progress(reply.nested()?)?;
            let outcome = call_outcome(reply.nested()?, &call_id)?;
            let mut unicast_fields = reply.nested()?;
            let unicast = if unicast_fields.is_empty() {
                None
            } else {
                let pending_outcome = call_outcome(unicast_fields.nested()?, &call_id)?;
                unicast_fields.finish()?;
                Some(UnicastStatus { pending_outcome })
            };
            let attempts = reply.number()?;
            let decided_outcome = decided_outcome(reply.nested()?, &call_id)?;
            reply.finish()?;
            Ok(StatusRead::Status(Box::new(CallStatus {
                op_id,
                tenant,
                policy: Some(StatusPolicy {
                    dispatch: dispatch.into(),
                    timeout_ms,
                    encrypt_payloads,
                }),
                state,
                deadline,
                cancel_requested,
                progress,
                outcome,
                unicast,
                decided_outcome,
                attempts,
            })))
        }
        _ => Err(reply.unknown_tag(&tag)),
    }
}

#[cfg(test)]
#[path = "call_status_test.rs"]
mod call_status_test;
