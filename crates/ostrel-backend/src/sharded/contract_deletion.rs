use std::collections::BTreeSet;
use std::num::NonZeroU32;

use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_values::{DELETION_OPS_BUDGET, NodeId, deletion_lease};

use crate::types::{
    Admission, CallFilter, ClosureOwner, ContractDeletion, NewCall, OpClosureRefusal, OpsClosing,
    Page, Seq,
};
use crate::{Backend, BackendError, Result, ShardIndex, ShardableBackend};

use super::ShardedBackend;

/// How many calls of an op one look at a shard reads: a page of the listing by op, which a shard reads in chunks and
/// whose cost does not grow with the calls the shard holds in flight.
pub(super) const CALLS_SCANNED_PER_PAGE: u32 = 256;

/// The filter and the page of the look for calls of `op`, resuming after `after`. It carries no state filter: a
/// shard answers one by reading and ordering every call in flight it holds.
pub(super) fn scan_of_op(op: &OpId, after: Option<crate::types::Cursor>) -> (CallFilter, Page) {
    (
        CallFilter {
            op: Some(op.clone()),
            ..CallFilter::default()
        },
        Page {
            after,
            limit: NonZeroU32::MIN.saturating_add(CALLS_SCANNED_PER_PAGE - 1),
        },
    )
}

impl<B: ShardableBackend> ShardedBackend<B> {
    /// The ops of `ops` that have a call, on any shard, that is not terminal. A shard that cannot be asked fails the
    /// look: an op is never reported free for want of an answer.
    pub(super) async fn ops_with_live_calls(&self, ops: &BTreeSet<OpId>) -> Result<BTreeSet<OpId>> {
        let mut busy = BTreeSet::new();
        for op in ops {
            let mut after = None;
            loop {
                let (filter, page) = scan_of_op(op, after.take());
                let listed = self.calls(filter, page).await?;
                if listed.items.iter().any(|call| !call.state.is_terminal()) {
                    busy.insert(op.clone());
                    break;
                }
                match listed.next {
                    Some(next) => after = Some(next),
                    None => break,
                }
            }
        }
        Ok(busy)
    }

    /// Deletes the contract once its ops are closed to admission on every shard and have no call that is not
    /// terminal on any, and writes it on the home shard under the closure the home shard holds still. A call
    /// admitted before the closure of its shard is seen by the look; none is admitted under a closure that holds. An
    /// admission that finds a closure whose lease passed asks the home shard whether the contract stands
    /// ([`Self::admit_past_lapsed_closure`]), and the home shard orders that against this write. A shard that cannot
    /// be asked refuses the deletion, as the ops would stay open on it.
    pub(super) async fn delete_with_ops_closed(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        if ops.len() > DELETION_OPS_BUDGET {
            return Err(BackendError::Invalid {
                detail: format!(
                    "a deletion of {} ops is more than the {DELETION_OPS_BUDGET} that its closures are bounded for",
                    ops.len()
                ),
            });
        }
        let lease = deletion_lease(self.command_timeout, self.map.shard_count().get(), ops.len())
            .ok_or_else(|| BackendError::Invalid {
                detail: format!(
                    "a deletion of {} ops across {} shards at a command timeout of {:?} cannot be bounded by a lease",
                    ops.len(),
                    self.map.shard_count().get(),
                    self.command_timeout
                ),
            })?;
        let owner = ClosureOwner::of_deletion(&NodeId::generate());
        let decided = self
            .look_and_delete(&owner, package, expect_seq, ops, lease)
            .await;
        for shard in self.map.shards() {
            let reopened = match self.shard(shard) {
                Some(inner) => inner.reopen_ops(&owner, ops).await,
                None => Err(BackendError::Invalid {
                    detail: "the shard is not one of the router's".to_owned(),
                }),
            };
            if let Err(error) = reopened {
                tracing::warn!(
                    shard = shard.get(),
                    ?ops,
                    %error,
                    "the ops of a deleted contract could not be reopened on the shard: the first admission that finds their lease lapsed reopens them"
                );
            }
        }
        decided
    }

    async fn look_and_delete(
        &self,
        owner: &ClosureOwner,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
        lease: std::time::Duration,
    ) -> Result<ContractDeletion> {
        let home = self.map.home_shard();
        let home_first =
            std::iter::once(home).chain(self.map.shards().filter(|shard| *shard != home));
        for shard in home_first {
            if self.at(shard)?.close_ops(owner, ops, lease).await? == OpsClosing::Occupied {
                return Err(BackendError::NotExecuted {
                    source: "another deletion of a contract with these ops is on its way".into(),
                });
            }
        }
        let busy = self.ops_with_live_calls(ops).await?;
        if !busy.is_empty() && self.contract_stands_at(package, expect_seq).await? {
            return Ok(ContractDeletion::InUse { ops: busy });
        }
        for shard in self.map.shards() {
            if !self.at(shard)?.ops_closed_for(owner, ops).await? {
                return Err(closure_lapsed(shard));
            }
        }
        self.home()?
            .delete_contract_closed(owner, package, expect_seq, ops)
            .await
    }

    /// Admits `call` as its shard does, and where the shard found its op closed by a deletion whose lease passed
    /// and was never reopened, asks the home shard whether the contract still stands: if it does, the closure is
    /// ended there, so that a deletion that closed it cannot write, and here, and the call is admitted again; if it
    /// does not, the call is refused as the call of a deleted contract.
    pub(super) async fn admit_past_lapsed_closure(&self, call: NewCall) -> Result<Admission> {
        let first = self.admit_on_its_shard(call.clone()).await;
        let Err(error) = &first else {
            return first;
        };
        let Some(OpClosureRefusal::Lapsed { op }) = OpClosureRefusal::of(error) else {
            return first;
        };
        let ops = BTreeSet::from([op.clone()]);
        if !self.home()?.reclaim_ops(op.package(), &ops).await? {
            return Err(OpClosureRefusal::Deleted { op: op.clone() }.into_error());
        }
        self.of_call(&call.call_id)?
            .clear_lapsed_op_closures(&ops)
            .await?;
        self.admit_on_its_shard(call).await
    }
}

fn closure_lapsed(shard: ShardIndex) -> BackendError {
    BackendError::NotExecuted {
        source: format!(
            "the closure of the ops on shard {shard:?} did not last until the deletion"
        )
        .into(),
    }
}

#[cfg(test)]
#[path = "contract_deletion_test.rs"]
mod contract_deletion_test;
