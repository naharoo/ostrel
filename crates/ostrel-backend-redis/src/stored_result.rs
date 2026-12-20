use ostrel_backend::Result;
use ostrel_backend::types::StoredResult;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use redis::Value;

use crate::call_record::branch_results;
use crate::outcomes::call_outcome;
use crate::reply::Fields;
use crate::scripts::ScriptName;

/// Reads the `result` script's reply: `absent`, or `result, [outcome], payload`. A unicast call's result has no
/// branches.
pub(crate) fn stored_result(call_id: &CallId, reply: Value) -> Result<Option<StoredResult>> {
    let mut reply = Fields::new(ScriptName::Result, reply)?;
    let tag = reply.text()?;
    match tag.as_str() {
        "absent" => {
            reply.finish()?;
            Ok(None)
        }
        "result" => {
            let outcome = call_outcome(reply.nested()?, &call_id.to_string())?;
            let payload = reply.bytes()?.to_vec();
            let branches = branch_results(reply.nested()?, &call_id.to_string())?;
            reply.finish()?;
            Ok(Some(StoredResult {
                outcome,
                payload,
                branches,
            }))
        }
        _ => Err(reply.unknown_tag(&tag)),
    }
}

/// Reads the `branch_results` script's reply: `absent`, or `branches, [[group, outcome, payload]]`.
pub(crate) fn stored_branch_results(
    call_id: &CallId,
    reply: Value,
) -> Result<Option<Vec<BranchResult>>> {
    let mut reply = Fields::new(ScriptName::BranchResults, reply)?;
    let tag = reply.text()?;
    match tag.as_str() {
        "absent" => {
            reply.finish()?;
            Ok(None)
        }
        "branches" => {
            let branches = branch_results(reply.nested()?, &call_id.to_string())?;
            reply.finish()?;
            Ok(Some(branches))
        }
        _ => Err(reply.unknown_tag(&tag)),
    }
}

#[cfg(test)]
#[path = "stored_result_test.rs"]
mod stored_result_test;
