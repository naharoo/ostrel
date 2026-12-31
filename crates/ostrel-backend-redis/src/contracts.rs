use std::collections::BTreeSet;

use ostrel_backend::types::{
    ClosureOwner, ContractChange, ContractChanges, ContractDeletion, PutRevision, Revision,
    RevisionMeta, RevisionNumber, RevisionWrite, Seq,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use redis::Value;

use crate::error::RedisBackendError;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

const FORCED: &str = "1";
const NOT_FORCED: &str = "0";

/// The arguments of `put_revision`: the revision, the sequence the caller expects and the channel that
/// announces the change.
pub(crate) fn put_revision_args(w: &RevisionWrite, expect_seq: Seq, channel: &str) -> ScriptArgs {
    ScriptArgs::new()
        .text(&w.package)
        .text(&w.content_hash)
        .bytes(&w.descriptor_set)
        .text(&w.pushed_by)
        .text(if w.forced { FORCED } else { NOT_FORCED })
        .text(&w.change_summary)
        .text(expect_seq)
        .text(channel)
}

/// The arguments of the `delete_contract` script: the package, the expected sequence, the channel, who must hold
/// the closure of the ops (empty for nobody), then the ops whose use refuses the deletion.
pub(crate) fn delete_contract_args(
    package: &ContractPackage,
    expect_seq: Seq,
    channel: &str,
    closed_for: Option<&ClosureOwner>,
    ops: &BTreeSet<OpId>,
) -> ScriptArgs {
    ops.iter().fold(
        ScriptArgs::new()
            .text(package)
            .text(expect_seq)
            .text(channel)
            .text(closed_for.map_or("", ClosureOwner::as_str)),
        ScriptArgs::text,
    )
}

/// What a `delete_contract` script decided: the deletion as a revision write is decided, or the ops in use.
pub(crate) fn deletion_outcome(
    package: &ContractPackage,
    reply: Value,
) -> Result<ContractDeletion> {
    let mut reply = Fields::new(ScriptName::DeleteContract, reply)?;
    let tag = reply.text()?;
    if tag == "closure_lapsed" {
        reply.finish()?;
        return Err(BackendError::NotExecuted {
            source: "the closure of the ops did not last until the write of the deletion".into(),
        });
    }
    if tag != "in_use" {
        return Ok(ContractDeletion::Decided(decided_write(
            package, &tag, reply,
        )?));
    }
    let mut ops = BTreeSet::new();
    while !reply.is_empty() {
        ops.insert(reply.parse::<OpId>()?);
    }
    reply.finish()?;
    Ok(ContractDeletion::InUse { ops })
}

/// The outcome of a `put_revision` or `delete_contract` script for `package`. A contract that never had a
/// revision cannot be deleted (`Invalid`); a sequence or revision number the Backend cannot advance fails the
/// write without changing anything (`Internal`).
pub(crate) fn put_outcome(
    script: ScriptName,
    package: &ContractPackage,
    reply: Value,
) -> Result<PutRevision> {
    let mut reply = Fields::new(script, reply)?;
    let tag = reply.text()?;
    decided_write(package, &tag, reply)
}

/// The write `tag` and the rest of `reply` say a `put_revision` or `delete_contract` script decided.
fn decided_write(package: &ContractPackage, tag: &str, mut reply: Fields) -> Result<PutRevision> {
    let outcome = match tag {
        "written" => PutRevision::Written {
            seq: Seq::from(reply.number::<u64>()?),
            revision: revision_number(&mut reply)?,
        },
        "unchanged" => PutRevision::Unchanged {
            revision: revision_number(&mut reply)?,
        },
        "seq_mismatch" => PutRevision::SeqMismatch {
            current: Seq::from(reply.number::<u64>()?),
        },
        "unknown" => {
            return Err(BackendError::Invalid {
                detail: format!("contract {package} has never had a revision"),
            });
        }
        "seq_exhausted" => return Err(RedisBackendError::SeqExhausted.into()),
        "revisions_exhausted" => {
            return Err(RedisBackendError::RevisionsExhausted {
                package: package.clone(),
            }
            .into());
        }
        _ => return Err(reply.unknown_tag(tag)),
    };
    reply.finish()?;
    Ok(outcome)
}

/// The latest state of the contracts changed after the given sequence, as the `contracts` script lists them.
pub(crate) fn contract_changes(reply: Value) -> Result<ContractChanges> {
    let mut reply = Fields::new(ScriptName::Contracts, reply)?;
    let seq = Seq::from(reply.number::<u64>()?);
    let changes = reply
        .nested()?
        .rows()?
        .into_iter()
        .map(contract_change)
        .collect::<Result<_>>()?;
    reply.finish()?;
    Ok(ContractChanges { seq, changes })
}

fn contract_change(mut row: Fields) -> Result<ContractChange> {
    let package: ContractPackage = row.parse()?;
    let state = row.text()?;
    let change = match state.as_str() {
        "deleted" => ContractChange::Deleted(package),
        "latest" => ContractChange::Latest(revision(package, row.nested()?)?),
        _ => return Err(row.unknown_tag(&state)),
    };
    row.finish()?;
    Ok(change)
}

/// A stored revision of `package`, or none.
pub(crate) fn stored_revision(package: &ContractPackage, reply: Value) -> Result<Option<Revision>> {
    if reply == Value::Nil {
        return Ok(None);
    }
    revision(package.clone(), Fields::new(ScriptName::Revision, reply)?).map(Some)
}

/// The stored revisions of `package`, oldest first.
pub(crate) fn revision_history(
    package: &ContractPackage,
    reply: Value,
) -> Result<Vec<RevisionMeta>> {
    Fields::new(ScriptName::Revisions, reply)?
        .rows()?
        .into_iter()
        .map(|mut row| {
            let meta = revision_meta(package.clone(), &mut row)?;
            row.finish()?;
            Ok(meta)
        })
        .collect()
}

fn revision(package: ContractPackage, mut row: Fields) -> Result<Revision> {
    let meta = revision_meta(package, &mut row)?;
    let descriptor_set = row.bytes()?;
    row.finish()?;
    Ok(Revision {
        meta,
        descriptor_set,
    })
}

/// Reads `revision, content hash, pushed_by, pushed_at, forced, change_summary`.
fn revision_meta(package: ContractPackage, row: &mut Fields) -> Result<RevisionMeta> {
    Ok(RevisionMeta {
        package,
        revision: revision_number(row)?,
        content_hash: row.parse()?,
        pushed_by: row.text()?,
        pushed_at: row.ts()?,
        forced: forced(row)?,
        change_summary: row.text()?,
    })
}

fn forced(row: &mut Fields) -> Result<bool> {
    let text = row.text()?;
    match text.as_str() {
        FORCED => Ok(true),
        NOT_FORCED => Ok(false),
        _ => Err(row.unexpected_word("a forced flag", &text)),
    }
}

fn revision_number(reply: &mut Fields) -> Result<RevisionNumber> {
    let number = reply.number::<u32>()?;
    RevisionNumber::try_from(number)
        .map_err(|_zero| reply.unexpected("a revision number", &Value::Int(i64::from(number))))
}

#[cfg(test)]
#[path = "contracts_test.rs"]
mod contracts_test;
