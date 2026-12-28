//! A group limit holds across the shards the calls of its op land on.

use bytes::Bytes;
use ostrel_backend::Backend;
use ostrel_backend::types::{
    AttemptResult, Claimed, DispatchedClaim, NotClaimed, Registration, Transition,
};
use ostrel_gateway_proto::identifiers::CallId;

use crate::sharded_test::{Rig, because, calls_of, is_claimed, rig, workers};
use crate::state::test_support::{
    QUEUE_EXPIRES_AT, claim_request, dispatch_to, ts, with_group_limit,
};

impl Rig {
    async fn limited_in(&self, shard: u16, limit: u32) -> CallId {
        let call = with_group_limit(self.call_in(shard), limit);
        let id = call.call_id;
        self.router.admit(call).await.unwrap();
        id
    }

    async fn limited_queued_in(&self, shard: u16, limit: u32) -> CallId {
        let id = self.limited_in(shard, limit).await;
        let moved = self
            .router
            .dispatch(&id, dispatch_to("workers", ts(QUEUE_EXPIRES_AT)))
            .await
            .unwrap();
        assert!(matches!(moved, Transition::Applied(_)));
        id
    }

    async fn claim(&self, registration: &Registration, claim_id: &str, max: u32) -> Claimed {
        self.router
            .claim_invocations(claim_request(registration, claim_id, max))
            .await
            .unwrap()
    }

    async fn finish(&self, claimed: &Claimed) {
        for invocation in &claimed.invocations {
            self.router
                .complete(
                    &invocation.attempt_ref,
                    AttemptResult::Ok {
                        result: Bytes::from_static(b"done"),
                    },
                    ostrel_backend::types::Next::Final,
                )
                .await
                .unwrap();
        }
    }
}

fn claimed_calls(answers: &[DispatchedClaim]) -> usize {
    answers.iter().filter(|answer| is_claimed(answer)).count()
}

#[tokio::test]
async fn a_group_limit_of_one_admits_one_of_two_unary_calls_on_different_shards() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let first = rig.limited_in(1, 1).await;
    let second = rig.limited_in(2, 1).await;

    let answers = [
        rig.combined(&first, &registration, "claim-1").await,
        rig.combined(&second, &registration, "claim-2").await,
    ];

    assert_eq!(claimed_calls(&answers), 1);
    assert_eq!(because(&answers[1]), NotClaimed::GroupAtLimit);
}

#[tokio::test]
async fn a_group_limit_of_one_lets_a_second_unary_call_on_another_shard_in_once_the_first_ended() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let first = rig.limited_in(1, 1).await;
    let second = rig.limited_in(2, 1).await;
    let DispatchedClaim::Claimed { invocation, .. } =
        rig.combined(&first, &registration, "claim-1").await
    else {
        panic!("the first call is claimed");
    };
    rig.router
        .complete(
            &invocation.attempt_ref,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            ostrel_backend::types::Next::Final,
        )
        .await
        .unwrap();

    let answer = rig.combined(&second, &registration, "claim-2").await;

    assert!(is_claimed(&answer));
}

#[tokio::test]
async fn a_group_limit_of_one_admits_one_of_two_queued_calls_on_different_shards() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    rig.limited_queued_in(1, 1).await;
    let second = rig.limited_queued_in(2, 1).await;

    let a = rig.claim(&registration, "claim-a", 5).await;
    let b = rig.claim(&registration, "claim-b", 5).await;

    let mut running = calls_of(&a);
    running.extend(calls_of(&b));
    assert_eq!(running.len(), 1, "the group runs one attempt of the op");
    assert_eq!(
        running,
        vec![second],
        "claim-a visits the shards from the one its id names"
    );
}

#[tokio::test]
async fn a_queued_call_on_another_shard_is_claimed_once_the_running_attempt_ended() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let first = rig.limited_queued_in(1, 1).await;
    let second = rig.limited_queued_in(2, 1).await;
    let a = rig.claim(&registration, "claim-a", 5).await;
    assert_eq!(
        rig.claim(&registration, "claim-b", 5)
            .await
            .invocations
            .len(),
        0
    );
    rig.finish(&a).await;

    let c = rig.claim(&registration, "claim-c", 5).await;

    let mut seen = calls_of(&a);
    seen.extend(calls_of(&c));
    seen.sort();
    let mut both = vec![first, second];
    both.sort();
    assert_eq!(seen, both);
}
