use std::time::Duration;

use ostrel_backend::types::{
    ClaimId, Expired, ExpiryId, ExpiryKind, ExpirySubject, ExpirySubjectKind,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use redis::Value;

use crate::error::RedisBackendError;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::Ttl;

/// Separates the parts of a branch or attempt subject in an expiry id. Neither call ids nor group names
/// contain it.
const SUBJECT_SEPARATOR: char = '|';

/// The id of the expiry entry about `subject`: the node id, the call id, `call_id|branch` or
/// `call_id|branch|attempt`, with an empty branch for a unicast call. Each kind of entry has one kind of
/// subject, so ids never collide within an index.
#[expect(
    clippy::expect_used,
    reason = "every subject's text starts with an identifier, which is never empty"
)]
pub(crate) fn expiry_id(subject: &ExpirySubject) -> ExpiryId {
    let text = match subject {
        ExpirySubject::Node(node_id) => node_id.to_string(),
        ExpirySubject::Call(call_id) => call_id.to_string(),
        ExpirySubject::Branch { call_id, branch } => {
            format!("{call_id}{SUBJECT_SEPARATOR}{branch}")
        }
        ExpirySubject::Attempt(attempt) => format!(
            "{}{SUBJECT_SEPARATOR}{}{SUBJECT_SEPARATOR}{}",
            attempt.call_id, attempt.branch, attempt.attempt
        ),
    };
    ExpiryId::try_from(text).expect("an expiry id starts with a non-empty identifier")
}

/// The entry with id `id` in the `kind` index, its subject read back from the id.
#[expect(
    clippy::expect_used,
    clippy::unwrap_in_result,
    reason = "the subject is read as the subject kind of `kind`, so it always matches"
)]
pub(crate) fn expired(kind: ExpiryKind, id: &str) -> Result<Expired, RedisBackendError> {
    let unreadable = || RedisBackendError::ExpiryIdUnreadable {
        kind,
        id: id.to_owned(),
    };
    let expiry_id = ExpiryId::try_from(id).map_err(|_empty| unreadable())?;
    let subject = subject(kind.subject_kind(), id).ok_or_else(unreadable)?;
    Ok(Expired::new(expiry_id, kind, subject)
        .expect("a subject read for its kind matches the kind"))
}

fn subject(kind: ExpirySubjectKind, id: &str) -> Option<ExpirySubject> {
    let mut parts = id.split(SUBJECT_SEPARATOR);
    let subject = match kind {
        ExpirySubjectKind::Node => ExpirySubject::Node(parts.next()?.parse().ok()?),
        ExpirySubjectKind::Call => ExpirySubject::Call(parts.next()?.parse().ok()?),
        ExpirySubjectKind::Branch => ExpirySubject::Branch {
            call_id: parts.next()?.parse().ok()?,
            branch: parts.next()?.parse().ok()?,
        },
        ExpirySubjectKind::Attempt => {
            let call_id: CallId = parts.next()?.parse().ok()?;
            let branch: Branch = parts.next()?.parse().ok()?;
            let attempt = AttemptNumber::try_from(parts.next()?.parse::<u32>().ok()?).ok()?;
            ExpirySubject::Attempt(AttemptRef {
                call_id,
                branch,
                attempt,
            })
        }
    };
    parts.next().is_none().then_some(subject)
}

/// A claim of up to `batch` due entries of `kind`, each hidden for `claim_ttl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExpiryClaim<'a> {
    kind: ExpiryKind,
    batch: u32,
    claim_ttl: Ttl,
    /// The id the claim is remembered under, for a reaper that may repeat or release it.
    claim_id: &'a ClaimId,
}

impl<'a> ExpiryClaim<'a> {
    pub(crate) fn new(
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
        claim_id: &'a ClaimId,
    ) -> Result<Self> {
        if batch == 0 {
            return Err(BackendError::Invalid {
                detail: "a claim of expired entries needs a batch of at least one".to_owned(),
            });
        }
        Ok(Self {
            kind,
            batch,
            claim_ttl: crate::ttl::ttl(claim_ttl)?,
            claim_id,
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        self.base_args()
    }

    /// The arguments of the step that claims, or with `replay` only answers what a claim of the id holds.
    pub(crate) fn args_replaying(&self, replay: bool) -> ScriptArgs {
        self.base_args().text(u8::from(replay))
    }

    fn base_args(&self) -> ScriptArgs {
        ScriptArgs::new()
            .text(self.kind.name())
            .text(self.batch)
            .text(self.claim_ttl.micros())
            .text(self.claim_id.as_str())
    }

    /// What a replaying step answered: the entries of the live claim, none for a claim the shard does not hold.
    pub(crate) fn replayed(&self, reply: Value) -> Result<Option<Vec<Expired>>> {
        let mut fields = Fields::new(ScriptName::ClaimExpired, reply.clone())?;
        if fields.text()? == "none" {
            fields.finish()?;
            return Ok(None);
        }
        self.claimed(reply).map(Some)
    }

    /// The claimed entries, earliest due first.
    pub(crate) fn claimed(&self, reply: Value) -> Result<Vec<Expired>> {
        let mut reply = Fields::new(ScriptName::ClaimExpired, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "claimed" => {
                let mut ids = reply.nested()?;
                reply.finish()?;
                let mut claimed = Vec::new();
                while !ids.is_empty() {
                    claimed.push(expired(self.kind, &ids.text()?)?);
                }
                Ok(claimed)
            }
            "claim_reused" => Err(BackendError::Invalid {
                detail: "a claim id was sent again with another batch or claim ttl".to_owned(),
            }),
            "beyond_time_range" => Err(crate::ttl::beyond_range(self.claim_ttl, &mut reply)),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

/// Giving up the live claim `claim_id` of `kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExpiryRelease<'a> {
    kind: ExpiryKind,
    claim_id: &'a ClaimId,
}

impl<'a> ExpiryRelease<'a> {
    pub(crate) fn new(kind: ExpiryKind, claim_id: &'a ClaimId) -> Self {
        Self { kind, claim_id }
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        ScriptArgs::new()
            .text(self.kind.name())
            .text(self.claim_id.as_str())
    }
}

/// Reads the `release_expired` script's reply.
pub(crate) fn released(reply: Value) -> Result<()> {
    let mut reply = Fields::new(ScriptName::ReleaseExpired, reply)?;
    let tag = reply.text()?;
    if tag != "released" {
        return Err(reply.unknown_tag(&tag));
    }
    reply.finish()
}

/// Removing entries of one kind by their ids, on behalf of the claim that holds them. Ids of no entry of the kind,
/// and entries another claim holds or nobody claimed, change nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExpiryAck<'a> {
    kind: ExpiryKind,
    claim_id: &'a ClaimId,
    ids: &'a [ExpiryId],
}

impl<'a> ExpiryAck<'a> {
    /// None for no ids, which has nothing to remove.
    pub(crate) fn new(
        kind: ExpiryKind,
        claim_id: &'a ClaimId,
        ids: &'a [ExpiryId],
    ) -> Option<Self> {
        (!ids.is_empty()).then_some(Self {
            kind,
            claim_id,
            ids,
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        ScriptArgs::new()
            .text(self.kind.name())
            .text(self.claim_id.as_str())
            .list(self.ids.iter())
    }
}

/// Reads the `ack_expired` script's reply.
pub(crate) fn acknowledged(reply: Value) -> Result<()> {
    let mut reply = Fields::new(ScriptName::AckExpired, reply)?;
    let tag = reply.text()?;
    if tag != "acked" {
        return Err(reply.unknown_tag(&tag));
    }
    reply.finish()
}

#[cfg(test)]
#[path = "expiry_test.rs"]
mod expiry_test;
