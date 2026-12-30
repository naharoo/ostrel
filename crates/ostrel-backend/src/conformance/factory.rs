use std::sync::Arc;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::CallId;

use super::Hold;
use crate::types::QuotaCheck;
use crate::{Backend, BoxError, ManualClock};

/// Creates the Backends the conformance suite runs against: a new one, without state, for every test.
/// A fact a Backend may keep beside the record of a call only to answer `call_status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFact {
    /// The timeout the call's policy gave it.
    TimeoutMs,
    /// Whether the call's payloads are encrypted.
    Encrypt,
}

pub trait BackendFactory: Sync {
    type Backend: Backend;

    /// A new Backend whose time is `clock`'s time, so tests control Backend time by moving `clock`.
    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send;

    /// Whether the Backends this makes publish notifications. The tests that hold a subscription are not run on
    /// one that does not.
    fn publishes_notifications(&self) -> bool {
        true
    }

    /// How long past its time to live the Backends this makes keep a Dedup Record or an admit answer from a sweep.
    /// The sweeps of dedup are read past the window and this, which must stay within the ceiling the catalogue
    /// allows.
    fn dedup_sweep_margin(&self) -> Duration {
        Duration::ZERO
    }

    /// The catalogue tests, by their test names, this factory does not run yet: each is a known gap with a cause
    /// the factory's owner has recorded, and leaves the list when the cause is gone. A test that is listed counts
    /// as run in the suite's totals, so the list stays short and is read in review.
    fn deferred(&self) -> &'static [&'static str] {
        &[]
    }

    /// A new Backend like [`Self::create`]'s whose layout was never set up, for the one test that sets it up
    /// itself. A factory whose Backends have no layout to set up gives what `create` gives.
    fn create_unmigrated(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send {
        self.create(clock)
    }

    /// Loses the record of `call_id` from `backend` as a failover that lost its write would, and nothing else:
    /// every other record that names the call stays. A factory whose Backend the suite cannot do this to
    /// answers an error, so that a test that needs it fails and never passes without having lost the call.
    fn lose_call(
        &self,
        backend: &Self::Backend,
        call_id: &CallId,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let _ = (backend, call_id);
        std::future::ready(Err("this factory cannot lose a call".into()))
    }

    /// Removes from `backend` the `facts` it keeps beside the record of `call_id` only to answer `call_status`,
    /// as a call admitted by a node that did not keep them lacks them, and nothing else. A factory whose Backend
    /// keeps nothing of the kind, or keeps facts that nothing reads back, answers `Ok`, because forgetting them
    /// cannot be observed and the call is already as such a call is; a Backend that keeps them, reads them
    /// and cannot lose them, or finds one of them already missing, answers an error, so that a test never
    /// passes without having removed exactly what it names.
    fn forget_status_facts(
        &self,
        backend: &Self::Backend,
        call_id: &CallId,
        facts: &[StatusFact],
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let _ = (backend, call_id, facts);
        std::future::ready(Err(
            "this factory cannot forget the facts of a status".into()
        ))
    }

    /// How many shards the Backends this makes have. The tests of what several shards do, a shard that is down, a
    /// shard whose clock is not the others' and a reservation, run on a factory of two or more and are a pass
    /// of nothing on one.
    fn shard_count(&self) -> u16 {
        1
    }

    /// Whether the clocks of this factory's shards read different times from the start. A suite that runs on
    /// such a factory takes the times a call's shard stamped as the times the call was admitted at, so that
    /// every absolute a test then sends is derived from a time the shard that holds the call returned.
    fn clocks_apart(&self) -> bool {
        false
    }

    /// Makes every operation routed to `shard` of `backend` fail as not executed, as a dead connection does,
    /// until [`Self::restore_shard`].
    fn fail_shard(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let _ = (backend, shard);
        std::future::ready(Err("this factory cannot take a shard down".into()))
    }

    /// Lets `shard` of `backend` answer again after [`Self::fail_shard`].
    fn restore_shard(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let _ = (backend, shard);
        std::future::ready(Err("this factory cannot bring a shard back".into()))
    }

    /// Another router over the shards of `backend`, that remembers nothing of it: another node of the deployment,
    /// or this node after a restart.
    fn another_router(
        &self,
        backend: &Self::Backend,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send {
        let _ = backend;
        std::future::ready(Err("this factory cannot make another router".into()))
    }

    /// Closes a gate in front of every later step of `shard` of `backend` that works under a group limit: each
    /// waits there until the returned [`Hold`] is released. Another call for the same shard closes a gate of its own
    /// and leaves the steps already held where they are.
    fn hold_limited_steps_of(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<Arc<Hold>, BoxError>> + Send {
        let _ = (backend, shard);
        std::future::ready(Err("this factory cannot hold the steps of a shard".into()))
    }

    /// Closes a gate in front of every later `delete_contract` of `shard` of `backend`: each waits there until the
    /// returned [`Hold`] is released.
    fn hold_contract_deletions_of(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<Arc<Hold>, BoxError>> + Send {
        let _ = (backend, shard);
        std::future::ready(Err(
            "this factory cannot hold the deletions of a shard".into()
        ))
    }

    /// Sets the clock of `shard` of `backend` `micros` ahead of the clock the tests move, or behind it when
    /// negative, and keeps it there as that clock moves.
    fn skew_shard_clock(
        &self,
        backend: &Self::Backend,
        shard: u16,
        micros: i64,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let _ = (backend, shard, micros);
        std::future::ready(Err("this factory cannot skew the clock of a shard".into()))
    }

    /// Takes the reservation of `quota` for `holder` on the shard that enforces it and does nothing else, as a
    /// node that died between the two steps of an admission leaves it.
    fn strand_reservation(
        &self,
        backend: &Self::Backend,
        holder: &CallId,
        quota: &QuotaCheck,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let _ = (backend, holder, quota);
        std::future::ready(Err("this factory cannot strand a reservation".into()))
    }

    /// How many lapsed reservations `backend` has taken back.
    fn reclaimed_reservations(
        &self,
        backend: &Self::Backend,
    ) -> impl Future<Output = Result<u64, BoxError>> + Send {
        let _ = backend;
        std::future::ready(Err(
            "this factory does not count reclaimed reservations".into()
        ))
    }
}
