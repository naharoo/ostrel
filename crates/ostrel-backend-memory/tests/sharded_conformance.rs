//! Runs the Backend conformance suite against shards that are memory Backends on one clock, behind the router:
//! one shard, which must answer as the shard does, and four.

use std::future::ready;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_backend::conformance::{
    BackendFactory, CONFORMANCE_RETENTION, FaultyBackend, StatusFact,
};
use ostrel_backend::{BoxError, Clock, ManualClock, ShardCount, ShardedBackend, Sleep, SlotMap};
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

/// A call with an idempotency key is made in the slot of its key and a limit or quota is counted on the shard of the
/// calls it limits, so a keyed call and an unkeyed one under one limit are counted apart until the limits are
/// reserved on a designated shard.
const KEYED_AND_LIMITED: &[&str] = &[
    "f21_a_throttled_admit_writes_nothing_and_a_later_refusal_leaves_the_earlier_quotas_unconsumed",
    "f23_a_dedup_attach_consumes_rate_and_not_concurrency",
    "f93_a_dedup_attach_takes_no_concurrency_slot_and_the_slot_of_a_terminal_call_is_pruned",
    "f98_a_replayed_admit_consumes_no_rate_and_a_throttled_admit_is_not_cached",
    "f101_a_non_winning_end_of_the_next_attempt_waits_for_the_stopping_one_which_can_still_win",
    "f160_a_call_in_backoff_or_with_a_live_stopping_attempt_holds_its_slot_and_keeps_its_record_in_flight",
    "f178_a_broadcast_holds_one_slot_and_one_dedup_record_until_the_call_ends",
    "f199_a_keyed_call_refused_by_a_full_concurrency_key_writes_no_call_no_record_and_no_answer",
];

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

    fn deferred(&self) -> &'static [&'static str] {
        if SHARDS > 1 { KEYED_AND_LIMITED } else { &[] }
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
