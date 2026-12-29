//! How many steps of a claim wait on one another: the claim of a registration costs the same number of steps one
//! after another on two shards as on eight, because the shards that hold nothing for it are asked together.

use std::sync::Arc;

use ostrel_backend::conformance::{FaultyBackend, StepTape};
use ostrel_backend::types::{ClaimId, Transition};
use ostrel_backend::{
    Backend, ManualClock, ShardCount, ShardIndex, ShardableBackend, ShardedBackend, SlotMap,
};
use ostrel_gateway_proto::identifiers::{CallId, Slot};

use crate::MemoryBackend;
use crate::sharded_test::workers;
use crate::state::test_support::{
    QUEUE_EXPIRES_AT, claim_request, create, dispatch_to, new_call, ts,
};

/// The steps one after another an empty claim takes: the anchor opened, the claim on the shard the id names with
/// the credits it reserves and settles, the others asked together, the anchor settled.
const EMPTY_CLAIM: usize = 6;

/// The steps one after another a claim takes that finds its invocation on another shard than the one the id names:
/// those of an empty one and the claim, with its credits, on the shard that holds it.
const CLAIM_ON_ANOTHER_SHARD: usize = 9;

struct Rig {
    router: ShardedBackend<FaultyBackend<MemoryBackend>>,
    map: SlotMap,
    tape: Arc<StepTape>,
}

fn rig(shards: u16) -> Rig {
    let clock = Arc::new(ManualClock::new(ts(1_000)));
    let map = SlotMap::new(ShardCount::new(shards).unwrap());
    let tape = Arc::new(StepTape::default());
    let backends = (0..shards)
        .map(|_| {
            let shard = FaultyBackend::new(MemoryBackend::new(Arc::<ManualClock>::clone(&clock)));
            shard.faults().tape_steps(&tape);
            shard
        })
        .collect();
    Rig {
        router: ShardedBackend::new(map, backends).unwrap(),
        map,
        tape,
    }
}

impl Rig {
    async fn queue_in(&self, shard: u16) -> CallId {
        let first = self.map.slots_of(ShardIndex::new(shard)).unwrap().start;
        let mut call = new_call(&create(), ts(1_000_000));
        call.call_id = call.call_id.with_slot(Slot::new(first).unwrap());
        call.record.call_id = call.call_id.to_string();
        let id = call.call_id;
        self.router.admit(call).await.unwrap();
        let moved = self
            .router
            .dispatch(&id, dispatch_to("workers", ts(QUEUE_EXPIRES_AT)))
            .await
            .unwrap();
        assert!(matches!(moved, Transition::Applied(_)));
        id
    }

    /// The steps one after another that a claim of the registration under `claim_id` takes.
    async fn steps_of_claim(&self, claim_id: &str) -> usize {
        let registration = workers();
        self.router.register(registration.clone()).await.unwrap();
        self.tape.clear();
        self.router
            .claim_invocations(claim_request(&registration, claim_id, 10))
            .await
            .unwrap();
        self.tape.sequential_steps()
    }

    /// A shard other than the one that `claim_id` names, the last the claim would visit.
    fn last_visited(&self, claim_id: &str) -> u16 {
        let start = self
            .router
            .anchor_of(&ClaimId::try_from(claim_id).unwrap())
            .get();
        (start + self.map.shard_count().get() - 1) % self.map.shard_count().get()
    }
}

#[tokio::test]
async fn an_empty_claim_takes_no_more_steps_one_after_another_on_eight_shards_than_on_two() {
    let mut steps = Vec::new();
    for shards in [2, 4, 8] {
        steps.push((shards, rig(shards).steps_of_claim("claim-a").await));
    }

    assert!(
        steps.iter().all(|(_, taken)| *taken <= EMPTY_CLAIM),
        "{steps:?}"
    );
}

#[tokio::test]
async fn a_claim_that_finds_its_invocation_on_the_last_shard_it_would_visit_takes_as_few_steps_on_eight_shards()
 {
    let mut steps = Vec::new();
    for shards in [2, 4, 8] {
        let rig = rig(shards);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        let queued = rig.queue_in(rig.last_visited("claim-a")).await;
        rig.tape.clear();
        let claimed = rig
            .router
            .claim_invocations(claim_request(&registration, "claim-a", 10))
            .await
            .unwrap();
        assert_eq!(
            claimed
                .invocations
                .iter()
                .map(|invocation| invocation.attempt_ref.call_id)
                .collect::<Vec<_>>(),
            vec![queued]
        );
        steps.push((shards, rig.tape.sequential_steps()));
    }

    assert!(
        steps
            .iter()
            .all(|(_, taken)| *taken <= CLAIM_ON_ANOTHER_SHARD),
        "{steps:?}"
    );
}

#[tokio::test]
async fn a_shard_with_nothing_queued_for_the_registration_may_not_claim() {
    let rig = rig(2);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let request = claim_request(&registration, "claim-a", 10);

    let answers = (0..2)
        .map(|shard| rig.router.shard(ShardIndex::new(shard)).unwrap())
        .map(|shard| shard.may_claim(&request));

    for answer in answers {
        assert!(!answer.await.unwrap());
    }
}

#[tokio::test]
async fn a_shard_with_an_invocation_queued_for_the_registration_may_claim() {
    let rig = rig(2);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    rig.queue_in(1).await;
    let request = claim_request(&registration, "claim-a", 10);

    let shard_0 = rig.router.shard(ShardIndex::new(0)).unwrap();
    let shard_1 = rig.router.shard(ShardIndex::new(1)).unwrap();

    assert!(!shard_0.may_claim(&request).await.unwrap());
    assert!(shard_1.may_claim(&request).await.unwrap());
}

#[tokio::test]
async fn a_shard_that_does_not_hold_the_registration_may_claim() {
    let rig = rig(2);
    let registration = workers();
    let request = claim_request(&registration, "claim-a", 10);

    let shard = rig.router.shard(ShardIndex::new(0)).unwrap();

    assert!(shard.may_claim(&request).await.unwrap());
}
