use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    ClaimContinuation, ClaimId, ClaimRequest, Claimed, GatedClaim, GroupRoom, Invocation,
    RevisionNumber, expires_at,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{AttemptRef, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::Ts;
use redis::Value;

use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::Ttl;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ClaimError {
    #[error("a claim needs a max of at least one invocation")]
    NoInvocations,
    #[error("claim {claim_id} was made as another claim")]
    Reused { claim_id: ClaimId },
    #[error("{text:?} is not a continuation handed out by a claim of registration {reg_id}")]
    NotThisRegistrations { text: String, reg_id: RegId },
}

impl From<ClaimError> for BackendError {
    fn from(error: ClaimError) -> Self {
        match error {
            ClaimError::NoInvocations | ClaimError::NotThisRegistrations { .. } => Self::Invalid {
                detail: error.to_string(),
            },
            ClaimError::Reused { .. } => Self::Conflict {
                detail: error.to_string(),
            },
        }
    }
}

/// A claim of at least one invocation, each leased for a ttl the Backend can represent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Claiming<'r> {
    request: &'r ClaimRequest,
    lease_ttl: Ttl,
}

impl<'r> Claiming<'r> {
    pub(crate) fn new(request: &'r ClaimRequest) -> Result<Self> {
        if request.max == 0 {
            return Err(ClaimError::NoInvocations.into());
        }
        if let Some(continuation) = &request.continuation {
            check_continuation(continuation, &request.reg_id)?;
        }
        Ok(Self {
            request,
            lease_ttl: crate::ttl::ttl(request.lease_ttl)?,
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        self.base_args()
    }

    /// The arguments of the step that claims, or with `replay` only answers what the claim was answered, and the
    /// room it was given for the limited ops that run on other shards.
    pub(crate) fn args_in(&self, mode: &str, room: Option<&GroupRoom>) -> ScriptArgs {
        room_args(room, self.base_args().text(mode))
    }

    fn base_args(&self) -> ScriptArgs {
        let r = self.request;
        ScriptArgs::new()
            .text(&r.claim_id)
            .text(r.reg_id)
            .text(&r.session_id)
            .text(r.node_id)
            .text(r.max)
            .text(self.lease_ttl.micros())
            .text(ostrel_backend::CLAIM_REPLAY_WINDOW.as_micros())
            .text(ostrel_backend::CLAIM_PASS_BOUND)
            .text(
                r.continuation
                    .as_ref()
                    .map_or("", ClaimContinuation::as_str),
            )
    }

    fn continuation_not_served(&self) -> BackendError {
        ClaimError::NotThisRegistrations {
            text: self
                .request
                .continuation
                .as_ref()
                .map_or_else(String::new, ClaimContinuation::to_string),
            reg_id: self.request.reg_id,
        }
        .into()
    }

    /// What a gated step answered: the ops it wants room named for, or what the claim answers.
    pub(crate) fn gated(&self, reply: Value) -> Result<GatedClaim> {
        let mut fields = Fields::new(ScriptName::Claim, reply.clone())?;
        if fields.text()? == "wanting" {
            let group: ostrel_gateway_proto::identifiers::GroupName = fields.parse()?;
            let mut ops = fields.nested()?;
            fields.finish()?;
            let mut wanting = Vec::new();
            while !ops.is_empty() {
                wanting.push((ops.parse::<OpId>()?, group.clone()));
            }
            return Ok(GatedClaim {
                claimed: Claimed::default(),
                wanting,
            });
        }
        Ok(GatedClaim {
            claimed: self.claimed(reply)?,
            wanting: Vec::new(),
        })
    }

    /// What a replaying step answered: nothing when the claim was not made on this shard.
    pub(crate) fn replayed(&self, reply: Value) -> Result<Option<Claimed>> {
        let mut fields = Fields::new(ScriptName::Claim, reply.clone())?;
        if fields.text()? == "none" {
            fields.finish()?;
            return Ok(None);
        }
        self.claimed(reply).map(Some)
    }

    /// The claimed invocations in the order claimed, each built from the record its call was admitted with.
    pub(crate) fn claimed(&self, reply: Value) -> Result<Claimed> {
        let mut reply = Fields::new(ScriptName::Claim, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "claimed" => {
                let lease_expires_at = reply.ts()?;
                let invocations: Result<Vec<Invocation>> = reply
                    .nested()?
                    .rows()?
                    .into_iter()
                    .map(|row| invocation(row, lease_expires_at, self.lease_ttl.duration()))
                    .collect();
                let continuation = reply.text()?;
                let passed_over = reply.int()? == 1;
                reply.finish()?;
                let continuation = ClaimContinuation::try_from(continuation).ok();
                Ok(Claimed {
                    invocations: invocations?,
                    continuation,
                    passed_over,
                })
            }
            "not_served" => Err(self.continuation_not_served()),
            "reused" => Err(ClaimError::Reused {
                claim_id: self.request.claim_id.clone(),
            }
            .into()),
            "beyond_time_range" => Err(crate::ttl::beyond_range(self.lease_ttl, &mut reply)),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

/// Appends the room a step was given: whether there is one, where it ends (empty for no end), then a count and per
/// entry its op, group and how many attempts run elsewhere.
pub(crate) fn room_args(room: Option<&GroupRoom>, args: ScriptArgs) -> ScriptArgs {
    let Some(room) = room else {
        return args.text(0);
    };
    let args = args.text(1).text(
        room.ends_at()
            .map_or_else(String::new, |at| at.unix_micros().to_string()),
    );
    room.entries().fold(
        args.text(room.entries().len()),
        |args, (op, group, running)| args.text(op).text(group).text(running),
    )
}

/// Whether `continuation` is the text the claim script hands out for the claim of `reg_id`: its registration, and
/// for each queue either `"e"` or the score and member of an entry.
fn check_continuation(continuation: &ClaimContinuation, reg_id: &RegId) -> Result<()> {
    let refused = || ClaimError::NotThisRegistrations {
        text: continuation.to_string(),
        reg_id: *reg_id,
    };
    let value: serde_json::Value =
        serde_json::from_str(continuation.as_str()).map_err(|_not_json| refused())?;
    let object = value.as_object().filter(|object| object.len() == 2);
    let registration = object.and_then(|object| object.get("r")?.as_str());
    let queues = object.and_then(|object| object.get("q")?.as_object());
    let (Some(registration), Some(queues)) = (registration, queues) else {
        return Err(refused().into());
    };
    let is_position = |position: &serde_json::Value| match position {
        serde_json::Value::String(ended) => ended == "e",
        serde_json::Value::Array(entry) => matches!(
            entry.as_slice(),
            [serde_json::Value::String(score), serde_json::Value::String(_member)]
                if score.parse::<f64>().is_ok_and(f64::is_finite)
        ),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Object(_) => false,
    };
    if registration != reg_id.to_string() || !queues.values().all(is_position) {
        return Err(refused().into());
    }
    Ok(())
}

/// Reads `call_id, branch, attempt, deadline, record`. The record was checked when the call was admitted, so a
/// record that does not describe a deliverable call means the stored state is not what the adapter wrote.
pub(crate) fn invocation(
    mut row: Fields,
    lease_expires_at: Ts,
    lease_ttl: Duration,
) -> Result<Invocation> {
    let attempt_ref = AttemptRef {
        call_id: row.parse()?,
        branch: row.parse()?,
        attempt: row.attempt_number()?,
    };
    let deadline = row.ts()?;
    let record = row.call_record_init()?;
    let attempt_span_id = row.span_id()?;
    let forwarded_token = row.forwarded_token()?;
    let op: OpId = record
        .op_id
        .parse()
        .map_err(|_unparsable| row.unexpected_word("an op id", &record.op_id))?;
    let revision = RevisionNumber::try_from(record.revision).map_err(|_zero| {
        row.unexpected("a revision number", &Value::Int(record.revision.into()))
    })?;
    let exchange_pattern = match ExchangePattern::try_from(record.exchange_pattern) {
        Ok(ExchangePattern::Unspecified) | Err(_) => {
            return Err(row.unexpected(
                "an exchange pattern",
                &Value::Int(record.exchange_pattern.into()),
            ));
        }
        Ok(pattern) => pattern,
    };
    row.finish()?;
    let policy = record.policy.as_ref();
    let attempt_deadline = policy
        .and_then(|policy| policy.attempt_timeout_ms)
        .map(Duration::from_millis)
        .and_then(|timeout| expires_at(claimed_at(lease_expires_at, lease_ttl)?, timeout).ok());
    Ok(Invocation {
        attempt_ref,
        op,
        revision,
        exchange_pattern,
        deadline,
        idempotency_key: Some(record.idempotency_key).filter(|key| !key.is_empty()),
        payload: Bytes::from(record.request),
        metadata: Bytes::from(record.metadata),
        forward: Bytes::from(record.forward),
        forwarded_token,
        trace: record.trace.unwrap_or_default(),
        lease_expires_at,
        tenant: record.tenant,
        declared_errors: policy.map_or_default(|policy| policy.errors.clone()),
        progress_interval: policy
            .and_then(|policy| policy.progress_interval_ms)
            .map(Duration::from_millis),
        attempt_deadline,
        attempt_span_id,
        encrypt_payloads: policy.is_some_and(|policy| policy.encrypt_payloads),
    })
}

/// The claim's start, which the claim script leaves out of its reply: the lease it granted ends one ttl after it.
fn claimed_at(lease_expires_at: Ts, lease_ttl: Duration) -> Option<Ts> {
    let ttl_micros = i64::try_from(lease_ttl.as_micros()).ok()?;
    Ts::try_from(lease_expires_at.unix_micros().checked_sub(ttl_micros)?).ok()
}

#[cfg(test)]
#[path = "claim_test.rs"]
mod claim_test;
