use std::time::Duration;

use ostrel_gateway_proto::identifiers::{GroupName, OpId};

use super::ShardedBackend;
use super::reservation::RESERVATION_LEASE;
use super::routes::slot_of_key;
use crate::types::expires_at;
use crate::types::{ClaimId, ClaimRequest, Claimed, GatedClaim, GroupRoom};
use crate::{BackendError, Result, ShardIndex, ShardableBackend};

/// What a group whose lock another claim holds, or whose attempts on another shard cannot be counted, is told of
/// the attempts that run elsewhere: more than any limit, so that no limited attempt starts.
pub(super) const NO_ROOM: u32 = u32::MAX;

/// How long a room is good on the shard it is given to: half the lease of the locks it rests on, so that a lock
/// that lapsed while the router was slow, or whose shard's clock runs a little fast, is never relied on.
const ROOM_VALIDITY: Duration = Duration::from_secs(RESERVATION_LEASE.as_secs() / 2);

const _: () = assert!(ROOM_VALIDITY.as_secs() < RESERVATION_LEASE.as_secs());

/// How often a claim asks again for room after the shard refused the room it had or named more ops that want it.
pub(super) const ROOM_ATTEMPTS: usize = 3;

/// The limited ops of one group a router holds the lock of.
pub(super) struct Locked {
    holder: ClaimId,
    held: Vec<(OpId, GroupName)>,
}

impl<B: ShardableBackend> ShardedBackend<B> {
    /// The shard that enforces the group limit of `op` in `group`: the lock that lets one claim at a time start
    /// limited attempts of it is kept there.
    pub fn shard_of_group_limit(&self, op: &OpId, group: &GroupName) -> ShardIndex {
        self.map
            .shard_of(slot_of_key(&format!("group-limit/{op}/{group}")))
    }

    /// Locks each of `wanting` on the shard that enforces its limit and sums the attempts of its op that run on
    /// the shards other than `claiming`: the room a claim on `claiming` may start limited attempts under while
    /// the locks are held. An op whose lock another claim holds, or whose attempts cannot all be counted, is given
    /// no room.
    pub(super) async fn room_for(
        &self,
        claiming: ShardIndex,
        wanting: &[(OpId, GroupName)],
    ) -> Result<(GroupRoom, Locked)> {
        let begun = self.at(claiming)?.now().await?;
        let good_until =
            expires_at(begun, ROOM_VALIDITY).map_err(|error| BackendError::Internal {
                source: error.into(),
            })?;
        let token = ClaimId::generate();
        let mut room = GroupRoom::default().good_until(good_until);
        let mut locked = Locked {
            holder: token.clone(),
            held: Vec::with_capacity(wanting.len()),
        };
        for (op, group) in wanting {
            let enforcing = self.at(self.shard_of_group_limit(op, group))?;
            let running = match self
                .lock_retry
                .until_granted(|| {
                    enforcing.lock_group(op, group, &locked.holder, RESERVATION_LEASE)
                })
                .await
            {
                Ok(true) => {
                    locked.held.push((op.clone(), group.clone()));
                    match self.running_apart_from(claiming, op, group).await {
                        Ok(running) => running,
                        Err(error) => {
                            self.unlock(&locked).await;
                            return Err(error);
                        }
                    }
                }
                Ok(false) => NO_ROOM,
                Err(error) => {
                    self.unlock(&locked).await;
                    return Err(error);
                }
            };
            room = room.with_running_elsewhere(op.clone(), group.clone(), running);
        }
        Ok((room, locked))
    }

    /// Gives up the locks of `locked`; one that cannot be given up lapses with its lease.
    pub(super) async fn unlock(&self, locked: &Locked) {
        for (op, group) in &locked.held {
            if let Ok(enforcing) = self.at(self.shard_of_group_limit(op, group)) {
                let _lapses_with_its_lease =
                    enforcing.unlock_group(op, group, &locked.holder).await;
            }
        }
    }

    /// Gives up the locks unless the outcome of the step they protected is unknown: such a step may yet apply, and
    /// the locks then lapse with their lease, as the credit of a step of unknown outcome is kept.
    pub(super) async fn unlock_unless_unknown<T>(&self, locked: &Locked, outcome: &Result<T>) {
        if !matches!(
            outcome,
            Err(BackendError::Ambiguous { .. } | BackendError::Internal { .. })
        ) {
            self.unlock(locked).await;
        }
    }

    async fn running_apart_from(
        &self,
        claiming: ShardIndex,
        op: &OpId,
        group: &GroupName,
    ) -> Result<u32> {
        let mut running = 0_u32;
        for index in self.map.shards().filter(|shard| *shard != claiming) {
            match self.at(index)?.group_running(op, group).await {
                Ok(on_shard) => running = running.saturating_add(on_shard),
                Err(error) if error.proves_not_executed() => return Ok(NO_ROOM),
                Err(error) => return Err(error),
            }
        }
        Ok(running)
    }

    /// `claim_invocations` on `shard`: a claim that meets no candidate with a group limit is one step; one that
    /// does is refused by the shard, which writes nothing, until the locks of the limits are held and the attempts
    /// of the ops on the other shards are counted, and then claims in one step under the room those give.
    pub(super) async fn claim_on(
        &self,
        shard: ShardIndex,
        request: ClaimRequest,
    ) -> Result<Claimed> {
        let on = self.at(shard)?;
        let GatedClaim { claimed, wanting } = on
            .claim_invocations_gated(request.clone(), &GroupRoom::default())
            .await?;
        if wanting.is_empty() {
            return Ok(claimed);
        }
        let mut wanting = wanting;
        for _ in 0..ROOM_ATTEMPTS {
            let (room, locked) = self.room_for(shard, &wanting).await?;
            let answer = on.claim_invocations_gated(request.clone(), &room).await;
            self.unlock_unless_unknown(&locked, &answer).await;
            let GatedClaim {
                claimed,
                wanting: still,
            } = answer?;
            if still.is_empty() || !claimed.invocations.is_empty() {
                return Ok(claimed);
            }
            wanting = still;
        }
        Ok(Claimed::default())
    }
}
