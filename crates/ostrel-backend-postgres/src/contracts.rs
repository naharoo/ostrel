use std::collections::BTreeSet;

use bytes::Bytes;
use ostrel_backend::types::{
    ContractChange, ContractChanges, ContractDeletion, PutRevision, Revision, RevisionMeta,
    RevisionNumber, RevisionWrite, Seq,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use postgres_types::Type;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::error::PostgresBackendError;
use crate::functions::{column, only_row, parse_stored, unexpected, within};
use crate::time::ts_from_micros;

/// What a sequence the caller expected is sent as: one beyond what a `bigint` holds can never equal the stored
/// one, so it is sent as the largest, which the exhaustion check refuses anyway.
fn expected_sequence(expect_seq: Seq) -> i64 {
    i64::try_from(expect_seq.get()).unwrap_or(i64::MAX)
}

impl PostgresBackend {
    pub(crate) async fn store_revision(
        &self,
        w: RevisionWrite,
        expect_seq: Seq,
    ) -> Result<PutRevision> {
        let descriptor_set: &[u8] = &w.descriptor_set;
        let rows = self
            .mutate(
                "put_revision",
                &[
                    (&w.package.to_string(), Type::TEXT),
                    (&w.content_hash.as_str(), Type::TEXT),
                    (&descriptor_set, Type::BYTEA),
                    (&w.pushed_by, Type::TEXT),
                    (&w.forced, Type::BOOL),
                    (&w.change_summary, Type::TEXT),
                    (&expected_sequence(expect_seq), Type::INT8),
                ],
            )
            .await?;
        decided_write(only_row(&rows, "put_revision")?, &w.package, "put_revision")
    }

    pub(crate) async fn remove_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        let ops: Vec<String> = ops.iter().map(ToString::to_string).collect();
        let rows = self
            .mutate(
                "delete_contract",
                &[
                    (&package.to_string(), Type::TEXT),
                    (&expected_sequence(expect_seq), Type::INT8),
                    (&ops, Type::TEXT_ARRAY),
                ],
            )
            .await?;
        let row = only_row(&rows, "delete_contract")?;
        let outcome: String = column(row, 0)?;
        if outcome == "in_use" {
            let in_use: Vec<String> = column(row, 3)?;
            let ops = in_use
                .iter()
                .map(|op| parse_stored::<OpId>(op, "delete_contract"))
                .collect::<Result<_>>()?;
            return Ok(ContractDeletion::InUse { ops });
        }
        decided_write(row, package, "delete_contract").map(ContractDeletion::Decided)
    }

    pub(crate) async fn changes_since(&self, since: Seq) -> Result<ContractChanges> {
        let rows = self
            .read(
                "contracts_since",
                &[(&expected_sequence(since), Type::INT8)],
            )
            .await?;
        let first = rows
            .first()
            .ok_or_else(|| unexpected("contracts_since", "the current sequence"))?;
        let current: i64 = column(first, 0)?;
        let mut changes = Vec::new();
        for row in &rows {
            if column::<Option<String>>(row, 1)?.is_some() {
                changes.push(contract_change(row)?);
            }
        }
        Ok(ContractChanges {
            seq: sequence(current)?,
            changes,
        })
    }

    pub(crate) async fn stored_revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        let rows = self
            .read(
                "revision_of",
                &[
                    (&package.to_string(), Type::TEXT),
                    (&i64::from(rev.get()), Type::INT8),
                ],
            )
            .await?;
        rows.first()
            .map(|row| {
                Ok(Revision {
                    meta: revision_meta(row, 0, package)?,
                    descriptor_set: Bytes::from(column::<Vec<u8>>(row, 6)?),
                })
            })
            .transpose()
    }

    pub(crate) async fn revision_history(
        &self,
        package: &ContractPackage,
    ) -> Result<Vec<RevisionMeta>> {
        let rows = self
            .read("revisions_of", &[(&package.to_string(), Type::TEXT)])
            .await?;
        rows.iter()
            .map(|row| revision_meta(row, 0, package))
            .collect()
    }

    pub(crate) async fn sweep_revisions(&self, batch: u32) -> Result<u64> {
        let age = i64::try_from(self.retention.revision_age.as_micros())
            .map_err(|_beyond| unexpected("sweep_revisions", "an age in microseconds"))?;
        let rows = self
            .mutate(
                "sweep_revisions",
                &[
                    (&i64::from(batch), Type::INT8),
                    (&i64::from(self.retention.revisions.get()), Type::INT8),
                    (&age, Type::INT8),
                ],
            )
            .await?;
        let deleted: i64 = column(only_row(&rows, "sweep_revisions")?, 0)?;
        within(deleted, "sweep_revisions")
    }
}

fn sequence(value: i64) -> Result<Seq> {
    Ok(Seq::from(within::<u64>(value, "contracts_since")?))
}

fn revision_number(value: i64, function: &'static str) -> Result<RevisionNumber> {
    RevisionNumber::try_from(within::<u32>(value, function)?)
        .map_err(|_zero| unexpected(function, "a revision number from 1"))
}

/// What the function that wrote or deleted a revision decided.
fn decided_write(
    row: &Row,
    package: &ContractPackage,
    function: &'static str,
) -> Result<PutRevision> {
    let outcome: String = column(row, 0)?;
    match outcome.as_str() {
        "written" => Ok(PutRevision::Written {
            seq: sequence(column(row, 1)?)?,
            revision: revision_number(column(row, 2)?, function)?,
        }),
        "unchanged" => Ok(PutRevision::Unchanged {
            revision: revision_number(column(row, 2)?, function)?,
        }),
        "seq_mismatch" => Ok(PutRevision::SeqMismatch {
            current: sequence(column(row, 1)?)?,
        }),
        "unknown" => Err(BackendError::Invalid {
            detail: format!("contract {package} has never had a revision"),
        }),
        "seq_exhausted" => Err(PostgresBackendError::SeqExhausted.into()),
        "revisions_exhausted" => Err(PostgresBackendError::RevisionsExhausted {
            package: package.clone(),
        }
        .into()),
        _ => Err(unexpected(function, "a known outcome")),
    }
}

/// Reads `revision, content hash, pushed_by, pushed_at, forced, change_summary` from `first`.
fn revision_meta(row: &Row, first: usize, package: &ContractPackage) -> Result<RevisionMeta> {
    let function = "revision";
    Ok(RevisionMeta {
        package: package.clone(),
        revision: revision_number(column(row, first)?, function)?,
        content_hash: parse_stored(&column::<String>(row, first + 1)?, function)?,
        pushed_by: column(row, first + 2)?,
        pushed_at: ts_from_micros(column(row, first + 3)?)?,
        forced: column(row, first + 4)?,
        change_summary: column(row, first + 5)?,
    })
}

/// A row of `contracts_since`: `current, package, deleted, revision, hash, pushed_by, pushed_at, forced,
/// summary, descriptor set`.
fn contract_change(row: &Row) -> Result<ContractChange> {
    let package: ContractPackage = parse_stored(&column::<String>(row, 1)?, "contracts_since")?;
    if column::<bool>(row, 2)? {
        return Ok(ContractChange::Deleted(package));
    }
    Ok(ContractChange::Latest(Revision {
        meta: revision_meta(row, 3, &package)?,
        descriptor_set: Bytes::from(column::<Vec<u8>>(row, 9)?),
    }))
}

#[cfg(test)]
#[path = "contracts_test.rs"]
mod contracts_test;
