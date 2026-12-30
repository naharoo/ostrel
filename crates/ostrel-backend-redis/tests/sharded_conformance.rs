//! Runs the Backend conformance suite against shards that are Redis or Valkey Backends, each on a server of its
//! own, behind the router: the suite must answer on one, two and four shards as it does on the one Backend.

#[expect(
    dead_code,
    reason = "the support module serves several test binaries and this one uses neither its TLS servers nor its certificates"
)]
mod support;

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_backend::conformance::{
    BackendFactory, CONFORMANCE_RETENTION, FaultyBackend, Hold, StatusFact,
};
use ostrel_backend::types::{QuotaCheck, QuotaReservation, QuotaTerms, ReservationRequestId};
use ostrel_backend::{
    BoxError, Clock, LockRetry, ManualClock, RESERVATION_LEASE, ShardCount, ShardIndex,
    ShardableBackend, ShardedBackend, Sleep, SlotMap,
};
use ostrel_backend_redis::RedisBackend;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;
use support::{RunningServer, Server};
use tokio::sync::Mutex as AsyncMutex;

type Shard = FaultyBackend<RedisBackend>;

/// A shard's clock: the clock the tests move, shifted by an offset the tests may set, so that every shard moves
/// in lockstep and no two need read the same time.
struct ShiftedClock {
    base: Arc<ManualClock>,
    offset_micros: AtomicI64,
}

impl ShiftedClock {
    fn shift(at: Ts, by: i64) -> Ts {
        at.unix_micros()
            .checked_add(by)
            .and_then(|micros| Ts::try_from(micros).ok())
            .unwrap_or(at)
    }
}

impl Clock for ShiftedClock {
    fn now(&self) -> Ts {
        Self::shift(self.base.now(), self.offset_micros.load(Ordering::SeqCst))
    }

    fn sleep_until(&self, until: Ts) -> Sleep<'_> {
        self.base.sleep_until(Self::shift(
            until,
            -self.offset_micros.load(Ordering::SeqCst),
        ))
    }
}

/// The factory of one test: a server for each shard, which lives as long as the factory the suite holds for the
/// whole test, and the clocks of the shards its tests skew.
struct ShardedRedisFactory<const SHARDS: u16> {
    server: Server,
    running: AsyncMutex<Vec<RunningServer>>,
    clocks: Mutex<Vec<Arc<ShiftedClock>>>,
}

impl<const SHARDS: u16> ShardedRedisFactory<SHARDS> {
    fn new(server: Server) -> Self {
        Self {
            server,
            running: AsyncMutex::new(Vec::new()),
            clocks: Mutex::new(Vec::new()),
        }
    }

    fn clock_of(&self, shard: u16) -> Result<Arc<ShiftedClock>, BoxError> {
        self.clocks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(usize::from(shard))
            .cloned()
            .ok_or_else(|| BoxError::from("the factory made no such shard"))
    }
}

impl<const SHARDS: u16> BackendFactory for ShardedRedisFactory<SHARDS> {
    type Backend = ShardedBackend<Shard>;

    async fn create(&self, clock: Arc<ManualClock>) -> Result<Self::Backend, BoxError> {
        let count = ShardCount::new(SHARDS)?;
        let mut running = self.running.lock().await;
        if running.is_empty() {
            for _ in 0..SHARDS {
                running.push(self.server.start().await?);
            }
        }
        let key_prefix = format!("conformance-{}:", uuid::Uuid::now_v7());
        let mut clocks = Vec::new();
        let mut shards = Vec::new();
        for server in running.iter() {
            let shard_clock = Arc::new(ShiftedClock {
                base: Arc::clone(&clock),
                offset_micros: AtomicI64::new(0),
            });
            let backend = RedisBackend::connect_with_clock(
                server
                    .settings(&key_prefix)?
                    .with_retention(CONFORMANCE_RETENTION),
                Arc::clone(&shard_clock),
            )
            .await?;
            clocks.push(shard_clock);
            shards.push(FaultyBackend::new(backend));
        }
        *self.clocks.lock().unwrap_or_else(PoisonError::into_inner) = clocks;
        Ok(ShardedBackend::new(SlotMap::new(count), shards)?
            .with_lock_retry(LockRetry::on(Arc::new(NoWaiting)).asks(LOCK_ASKS)))
    }

    fn shard_count(&self) -> u16 {
        SHARDS
    }

    async fn lose_call(&self, backend: &Self::Backend, call_id: &CallId) -> Result<(), BoxError> {
        let owner = backend
            .shard(backend.map().shard_of(call_id.slot()))
            .ok_or("the call has no shard")?;
        Ok(owner.inner().lose_call(call_id).await?)
    }

    fn fail_shard(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        std::future::ready(
            backend
                .shard(ShardIndex::new(shard))
                .map(|held| held.faults().make_unavailable(u32::MAX))
                .ok_or_else(|| "the vehicle has no such shard".into()),
        )
    }

    fn restore_shard(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        std::future::ready(
            backend
                .shard(ShardIndex::new(shard))
                .map(|held| held.faults().make_unavailable(0))
                .ok_or_else(|| "the vehicle has no such shard".into()),
        )
    }

    fn another_router(
        &self,
        backend: &Self::Backend,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send {
        std::future::ready(Ok(backend.another_router()))
    }

    fn hold_limited_steps_of(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<Arc<Hold>, BoxError>> + Send {
        std::future::ready(
            backend
                .shard(ShardIndex::new(shard))
                .map(|held| held.faults().hold_limited_steps())
                .ok_or_else(|| "the vehicle has no such shard".into()),
        )
    }

    fn hold_contract_deletions_of(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<Arc<Hold>, BoxError>> + Send {
        std::future::ready(
            backend
                .shard(ShardIndex::new(shard))
                .map(|held| held.faults().hold_contract_deletions())
                .ok_or_else(|| "the vehicle has no such shard".into()),
        )
    }

    fn skew_shard_clock(
        &self,
        _backend: &Self::Backend,
        shard: u16,
        micros: i64,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        std::future::ready(self.clock_of(shard).map(|clock| {
            clock.offset_micros.store(micros, Ordering::SeqCst);
        }))
    }

    async fn strand_reservation(
        &self,
        backend: &Self::Backend,
        holder: &CallId,
        quota: &QuotaCheck,
    ) -> Result<(), BoxError> {
        let terms = QuotaTerms::of(quota)?;
        let enforcing = backend
            .shard(backend.shard_of_quota(&terms.key_hash()))
            .ok_or("the vehicle has no shard for the quota")?;
        enforcing
            .reserve_quota(QuotaReservation {
                terms,
                holder: *holder,
                request: ReservationRequestId::new("test", 0),
                lease: RESERVATION_LEASE,
            })
            .await?;
        Ok(())
    }

    fn reclaimed_reservations(
        &self,
        backend: &Self::Backend,
    ) -> impl Future<Output = Result<u64, BoxError>> + Send {
        std::future::ready(Ok(backend.reclaimed_reservations()))
    }

    async fn forget_status_facts(
        &self,
        backend: &Self::Backend,
        call_id: &CallId,
        facts: &[StatusFact],
    ) -> Result<(), BoxError> {
        let owner = backend
            .shard(backend.map().shard_of(call_id.slot()))
            .ok_or("the call has no shard")?;
        let fields: Vec<&str> = facts
            .iter()
            .map(|fact| match fact {
                StatusFact::TimeoutMs => "timeout_ms",
                StatusFact::Encrypt => "encrypt",
            })
            .collect();
        let removed = owner.inner().forget_status_facts(call_id, &fields).await?;
        if usize::try_from(removed) != Ok(fields.len()) {
            return Err(format!(
                "{removed} of the {} fields {fields:?} were removed from the call",
                fields.len()
            )
            .into());
        }
        Ok(())
    }
}

/// The asks of a claim for a group lock another claim holds: counted, never timed, so that the outcome of a test
/// does not depend on how long a holder takes. The asks follow one another with no pause, a dozen times the asks a
/// router of a node makes in its two seconds, so a holder deciding in a few round trips is always outwaited, while a
/// lock that is never released ends the ask in seconds with the no-room answer the test then fails on.
const LOCK_ASKS: u32 = 5_000;

/// A clock whose waits are over at once, for a retry that is bounded by its count of asks.
struct NoWaiting;

impl Clock for NoWaiting {
    fn now(&self) -> Ts {
        Ts::UNIX_EPOCH
    }

    fn sleep_until(&self, _until: Ts) -> Sleep<'_> {
        Box::pin(std::future::ready(()))
    }
}

mod redis_one_shard {
    ostrel_backend::run_conformance!(super::ShardedRedisFactory::<1>::new(super::Server::Redis));
}

mod redis_two_shards {
    ostrel_backend::run_conformance!(super::ShardedRedisFactory::<2>::new(super::Server::Redis));
}

mod redis_four_shards {
    ostrel_backend::run_conformance!(super::ShardedRedisFactory::<4>::new(super::Server::Redis));
}

mod valkey_two_shards {
    ostrel_backend::run_conformance!(super::ShardedRedisFactory::<2>::new(super::Server::Valkey));
}

mod valkey_four_shards {
    ostrel_backend::run_conformance!(super::ShardedRedisFactory::<4>::new(super::Server::Valkey));
}

/// What the shard that anchors a claim id owes the routers that send it, on a server of each kind.
macro_rules! anchor_scenarios {
    ($module:ident, $server:expr; $($name:ident),+ $(,)?) => {
        mod $module {
            use std::sync::Arc;

            use ostrel_backend::conformance::{BackendFactory, claim_anchor, conformance_start};
            use ostrel_backend::{ManualClock, ShardIndex};

            use super::{Server, ShardedRedisFactory};

            $(
                #[tokio::test]
                async fn $name() {
                    let clock = Arc::new(ManualClock::new(conformance_start()));
                    let factory = ShardedRedisFactory::<1>::new($server);
                    let backend = factory.create(Arc::clone(&clock)).await.unwrap();
                    let shard = backend.shard(ShardIndex::new(0)).unwrap();
                    claim_anchor::$name(shard, &clock).await.unwrap();
                }
            )+
        }
    };
}

anchor_scenarios!(redis_anchor_owners, Server::Redis;
    a_mark_in_the_lease_of_another_owner_is_occupied_and_unchanged,
    the_owner_that_opens_its_mark_again_finds_it_open_and_keeps_it,
    a_settle_by_an_owner_that_does_not_hold_the_mark_changes_nothing,
    a_mark_whose_lease_has_passed_is_taken_over_and_its_late_settle_changes_nothing,
    an_owner_whose_lease_has_passed_settles_its_mark_while_no_one_has_taken_it,
    a_mark_over_a_settled_one_answers_it_and_is_occupied_until_its_owner_settles,
    a_mark_that_was_removed_and_one_whose_retention_has_passed_are_free_to_open,
);

anchor_scenarios!(valkey_anchor_owners, Server::Valkey;
    a_mark_in_the_lease_of_another_owner_is_occupied_and_unchanged,
    the_owner_that_opens_its_mark_again_finds_it_open_and_keeps_it,
    a_settle_by_an_owner_that_does_not_hold_the_mark_changes_nothing,
    a_mark_whose_lease_has_passed_is_taken_over_and_its_late_settle_changes_nothing,
    an_owner_whose_lease_has_passed_settles_its_mark_while_no_one_has_taken_it,
    a_mark_over_a_settled_one_answers_it_and_is_occupied_until_its_owner_settles,
    a_mark_that_was_removed_and_one_whose_retention_has_passed_are_free_to_open,
);
