//! Runs the Backend conformance suite against shards that are memory Backends on one clock, behind the router:
//! one shard, which must answer as the shard does, and four.

use std::future::ready;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_backend::conformance::{
    BackendFactory, CONFORMANCE_RETENTION, FaultyBackend, Hold, StatusFact,
};
use ostrel_backend::types::{QuotaCheck, QuotaReservation, QuotaTerms};
use ostrel_backend::{
    BoxError, Clock, ManualClock, RESERVATION_LEASE, ShardCount, ShardableBackend, ShardedBackend,
    Sleep, SlotMap,
};
use ostrel_backend_memory::MemoryBackend;
use ostrel_gateway_proto::identifiers::{CallId, SLOT_COUNT, Slot};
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

/// The catalogue tests that keep a call under an idempotency key, which a Backend of several shards places on the
/// shard of the key, and set the clock the tests move to times that call's shard stamped: with that shard's clock
/// apart from the one they move, the times they set and the times the shard stamped are of two clocks. Each runs
/// on shards that read one clock; closing them needs a clock per call that the tests set.
const KEYED_CALLS_ON_A_CLOCK_OF_THEIR_OWN: &[&str] = &[
    "f101_a_non_winning_end_of_the_next_attempt_waits_for_the_stopping_one_which_can_still_win",
    "f139_a_completed_idempotent_call_keeps_its_result_until_its_record_expires",
    "f144_a_lost_answer_and_a_duplicated_admit_make_one_call",
    "f145_a_completed_record_attaches_with_its_cached_flag_by_the_size_of_the_result",
    "f156_a_waiting_call_keeps_its_dedup_record_in_flight_until_it_ends",
    "f182_a_cancel_by_key_executed_twice_or_whose_answer_was_lost_takes_effect_once",
    "f22_dedup_admits_a_new_call_attaches_an_equal_request_and_conflicts_with_another",
    "f24_an_expired_dedup_record_is_treated_absent",
    "f301_one_microsecond_before_the_call_deadline_the_end_of_the_stopping_attempt_completes_the_call_with_the_end_of_another_attempt",
    "f309_a_cancel_one_microsecond_before_the_call_deadline_leaves_the_end_of_the_stopping_attempt_to_complete_the_call_with_the_end_of_another_attempt",
    "f48_cancel_by_key_cancels_the_call_its_record_names_within_its_scope",
];

/// The factory of one test: when its shards' clocks are `APART_SECS` apart, the shard that holds the sample calls
/// reads the time the tests move, so that what the catalogue says of a call's own times holds, and every other
/// shard reads a time that many seconds apart per shard from it. The home shard reads the time the tests move, so the
/// divergence of a call's shard from the home shard is exercised only by the tests that skew one clock.
struct ShardedMemoryFactory<const SHARDS: u16, const APART_SECS: i64 = 0> {
    clocks: Mutex<Vec<Arc<ShiftedClock>>>,
}

impl<const SHARDS: u16, const APART_SECS: i64> ShardedMemoryFactory<SHARDS, APART_SECS> {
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

impl<const SHARDS: u16, const APART_SECS: i64> BackendFactory
    for ShardedMemoryFactory<SHARDS, APART_SECS>
{
    type Backend = ShardedBackend<Shard>;

    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send {
        ready(
            ShardCount::new(SHARDS)
                .map_err(BoxError::from)
                .and_then(|count| {
                    let call_shard = i64::from(
                        SlotMap::new(count)
                            .shard_of(Slot::new(SLOT_COUNT - 1).unwrap_or(Slot::HOME))
                            .get(),
                    );
                    let clocks: Vec<Arc<ShiftedClock>> = (0..SHARDS)
                        .map(|index| {
                            Arc::new(ShiftedClock {
                                base: Arc::clone(&clock),
                                offset_micros: AtomicI64::new(
                                    if i64::from(index) == call_shard || index == 0 {
                                        0
                                    } else {
                                        i64::from(index) * APART_SECS * 1_000_000
                                    },
                                ),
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

    fn clocks_apart(&self) -> bool {
        APART_SECS != 0
    }

    fn deferred(&self) -> &'static [&'static str] {
        if APART_SECS == 0 {
            &[]
        } else {
            KEYED_CALLS_ON_A_CLOCK_OF_THEIR_OWN
        }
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

    fn another_router(
        &self,
        backend: &Self::Backend,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send {
        ready(Ok(backend.another_router()))
    }

    fn hold_limited_steps_of(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<Arc<Hold>, BoxError>> + Send {
        ready(
            backend
                .shard(ostrel_backend::ShardIndex::new(shard))
                .map(|held| held.faults().hold_limited_steps())
                .ok_or_else(|| "the vehicle has no such shard".into()),
        )
    }

    fn hold_contract_deletions_of(
        &self,
        backend: &Self::Backend,
        shard: u16,
    ) -> impl Future<Output = Result<Arc<Hold>, BoxError>> + Send {
        ready(
            backend
                .shard(ostrel_backend::ShardIndex::new(shard))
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

mod four_shards_with_clocks_apart {
    ostrel_backend::run_conformance!(super::ShardedMemoryFactory::<4, 600>::new());
}
