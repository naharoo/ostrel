use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_values::NodeId;

use crate::types::{ClosureOwner, ContractDeletion, OpsClosing, Seq};
use crate::{BackendError, Result, ShardIndex, ShardableBackend};

use super::ShardedBackend;

/// How long a deletion holds the ops of its contract closed on a shard: longer than a deletion takes, so that a
/// router that died in the middle leaves the ops closed for no longer than this.
pub(super) const OPS_CLOSURE_LEASE: Duration = Duration::from_secs(30);

impl<B: ShardableBackend> ShardedBackend<B> {
    /// Deletes the contract once its ops are closed to admission on every shard and have no call that is not
    /// terminal on any: a call admitted before the closure is seen by that look, and none is admitted after it, so
    /// the deletion is decided at an instant when the ops have no call. A shard that cannot be asked refuses the
    /// deletion, as the ops would stay open on it.
    pub(super) async fn delete_with_ops_closed(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        let owner = ClosureOwner::of_deletion(&NodeId::generate());
        let decided = self.look_and_delete(&owner, package, expect_seq, ops).await;
        for shard in self.map.shards() {
            if let Some(inner) = self.shard(shard) {
                drop(inner.reopen_ops(&owner, ops).await);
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
    ) -> Result<ContractDeletion> {
        for shard in self.map.shards() {
            if self
                .at(shard)?
                .close_ops(owner, ops, OPS_CLOSURE_LEASE)
                .await?
                == OpsClosing::Occupied
            {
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
        self.home()?.delete_contract(package, expect_seq, ops).await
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
