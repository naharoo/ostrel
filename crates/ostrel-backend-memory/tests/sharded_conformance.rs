//! Runs the Backend conformance suite against shards that are memory Backends on one clock, behind the router:
//! one shard, which must answer as the shard does, and four.

use std::future::ready;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_backend::conformance::{
    BackendFactory, CONFORMANCE_RETENTION, FaultyBackend, StatusFact,
};
use ostrel_backend::types::{QuotaCheck, QuotaReservation, QuotaTerms};
use ostrel_backend::{
    BoxError, Clock, ManualClock, RESERVATION_LEASE, ShardCount, ShardableBackend, ShardedBackend,
    Sleep, SlotMap,
};
use ostrel_backend_memory::MemoryBackend;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

type Shard = FaultyBackend<MemoryBackend>;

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

/// The factory of one test: the clocks of the shards it made are the ones its tests skew.
struct ShardedMemoryFactory<const SHARDS: u16> {
    clocks: Mutex<Vec<Arc<ShiftedClock>>>,
}

impl<const SHARDS: u16> ShardedMemoryFactory<SHARDS> {
    fn new() -> Self {
        Self {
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

impl<const SHARDS: u16> BackendFactory for ShardedMemoryFactory<SHARDS> {
    type Backend = ShardedBackend<Shard>;

    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send {
        ready(
            ShardCount::new(SHARDS)
                .map_err(BoxError::from)
                .and_then(|count| {
                    let clocks: Vec<Arc<ShiftedClock>> = (0..SHARDS)
                        .map(|_| {
                            Arc::new(ShiftedClock {
                                base: Arc::clone(&clock),
                                offset_micros: AtomicI64::new(0),
                            })
                        })
                        .collect();
                    let shards = clocks
                        .iter()
                        .map(|shard_clock| {
                            FaultyBackend::new(
                                MemoryBackend::new(Arc::<ShiftedClock>::clone(shard_clock))
                                    .with_retention(CONFORMANCE_RETENTION),
                            )
                        })
                        .collect();
                    *self.clocks.lock().unwrap_or_else(PoisonError::into_inner) = clocks;
                    ShardedBackend::new(SlotMap::new(count), shards).map_err(BoxError::from)
                }),
        )
    }

    fn shard_count(&self) -> u16 {
        SHARDS
    }

    fn lose_call(
        &self,
        backend: &Self::Backend,
        call_id: &CallId,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let owner = backend.shard(backend.map().shard_of(call_id.slot()));
        ready(match owner {
            Some(shard) => shard.inner().lose_call(call_id).map_err(BoxError::from),
            None => Err("the call has no shard".into()),
        })
    }

    fn fail_shard(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        ready(
            backend
                .shard(ostrel_backend::ShardIndex::new(shard))
                .map(|held| held.faults().make_unavailable(u32::MAX))
                .ok_or_else(|| "the vehicle has no such shard".into()),
        )
    }

    fn restore_shard(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        ready(
            backend
                .shard(ostrel_backend::ShardIndex::new(shard))
                .map(|held| held.faults().make_unavailable(0))
                .ok_or_else(|| "the vehicle has no such shard".into()),
        )
    }

    fn skew_shard_clock(
        &self,
        _backend: &Self::Backend,
        shard: u16,
        micros: i64,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        ready(self.clock_of(shard).map(|clock| {
            clock.offset_micros.store(micros, Ordering::SeqCst);
        }))
    }

    fn strand_reservation(
        &self,
        backend: &Self::Backend,
        holder: &CallId,
        quota: &QuotaCheck,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let holder = *holder;
        let terms = QuotaTerms::of(quota).map_err(BoxError::from);
        async move {
            let terms = terms?;
            let enforcing = backend
                .shard(backend.shard_of_quota(&terms.key_hash()))
                .ok_or_else(|| BoxError::from("the vehicle has no shard for the quota"))?;
            enforcing
                .reserve_quota(QuotaReservation {
                    terms,
                    holder,
                    request: ostrel_backend::types::ReservationRequestId::new("test", 0),
                    lease: RESERVATION_LEASE,
                })
                .await?;
            Ok(())
        }
    }

    fn reclaimed_reservations(
        &self,
        backend: &Self::Backend,
    ) -> impl Future<Output = Result<u64, BoxError>> + Send {
        ready(Ok(backend.reclaimed_reservations()))
    }

    fn forget_status_facts(
        &self,
        _backend: &Self::Backend,
        _call_id: &CallId,
        _facts: &[StatusFact],
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        ready(Ok(()))
    }
}

mod one_shard {
    ostrel_backend::run_conformance!(super::ShardedMemoryFactory::<1>::new());
}

mod four_shards {
    ostrel_backend::run_conformance!(super::ShardedMemoryFactory::<4>::new());
}
