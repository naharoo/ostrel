//! Runs the Backend conformance suite against shards that are memory Backends on one clock, behind the router:
//! one shard, which must answer as the shard does, and four.

use std::future::ready;
use std::sync::Arc;

use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION, StatusFact};
use ostrel_backend::{BoxError, ManualClock, ShardCount, ShardedBackend, SlotMap};
use ostrel_backend_memory::MemoryBackend;
use ostrel_gateway_proto::identifiers::CallId;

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

struct ShardedMemoryFactory<const SHARDS: u16>;

impl<const SHARDS: u16> BackendFactory for ShardedMemoryFactory<SHARDS> {
    type Backend = ShardedBackend<MemoryBackend>;

    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send {
        ready(
            ShardCount::new(SHARDS)
                .map_err(BoxError::from)
                .and_then(|count| {
                    let shards = (0..SHARDS)
                        .map(|_| {
                            MemoryBackend::new(Arc::<ManualClock>::clone(&clock))
                                .with_retention(CONFORMANCE_RETENTION)
                        })
                        .collect();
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
            Some(shard) => shard.lose_call(call_id).map_err(BoxError::from),
            None => Err("the call has no shard".into()),
        })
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
    ostrel_backend::run_conformance!(super::ShardedMemoryFactory::<1>);
}

mod four_shards {
    ostrel_backend::run_conformance!(super::ShardedMemoryFactory::<4>);
}
