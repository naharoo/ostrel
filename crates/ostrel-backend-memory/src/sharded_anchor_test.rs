//! A claim id is anchored on a shard of its own, so that a claim sent again through another router, or after a
//! router restarted, is answered by the shard that holds its entries or refused, never started on a second shard.

use std::time::Duration;

use ostrel_backend::types::{ClaimId, ClaimRequest, Claimed, ExpiryKind, ExpirySubject};
use ostrel_backend::{Backend, ShardedBackend};

use crate::sharded_races_test::{Gated, Shard, gated};
use crate::sharded_replay_test::{STARTS_AT_TWO, STARTS_AT_ZERO, down, up};
use crate::sharded_test::calls_of;
use crate::state::test_support::claim_request;

fn refused_not_executed<T: std::fmt::Debug>(answer: &ostrel_backend::Result<T>) -> bool {
    matches!(answer, Err(error) if error.proves_not_executed())
}

/// Claims `request` through a router that is gone afterwards: the router is dropped, the shards remain.
async fn claimed_by_a_router_that_is_gone(rig: &Gated, request: &ClaimRequest) -> Claimed {
    let first: ShardedBackend<Shard> = rig.router.another_router();
    let claimed = first.claim_invocations(request.clone()).await.unwrap();
    drop(first);
    claimed
}

#[tokio::test]
async fn a_claim_sent_again_through_another_router_while_its_holder_is_down_is_refused_and_answered_when_it_is_up()
 {
    let rig = gated();
    let registration = rig.workers_kept_off(2);
    rig.router.register(registration.clone()).await.unwrap();
    let on_second = rig.queue_in(2).await;
    let on_third = rig.queue_in(3).await;
    let request = claim_request(&registration, STARTS_AT_TWO, 1);
    let first = rig.router.claim_invocations(request.clone()).await.unwrap();
    down(&rig, 2);
    let other = rig.router.another_router();

    let refused = other.claim_invocations(request.clone()).await;
    up(&rig, 2);
    let again = other.claim_invocations(request).await.unwrap();
    let next = other
        .claim_invocations(claim_request(&registration, STARTS_AT_ZERO, 10))
        .await
        .unwrap();

    assert_eq!(calls_of(&first), vec![on_second]);
    assert!(
        refused_not_executed(&refused),
        "the holder gave no answer: {refused:?}"
    );
    assert_eq!(again, first, "the replay answers the original entries");
    assert_eq!(
        calls_of(&next),
        vec![on_third],
        "the refused send took nothing of the other shards"
    );
}

#[tokio::test]
async fn a_claim_sent_again_through_another_router_is_refused_while_a_holder_other_than_its_anchor_is_down()
 {
    let rig = gated();
    let registration = rig.workers_kept_off(2);
    rig.router.register(registration.clone()).await.unwrap();
    let on_second = rig.queue_in(2).await;
    let on_third = rig.queue_in(3).await;
    let request = claim_request(&registration, STARTS_AT_ZERO, 1);
    let first = rig.router.claim_invocations(request.clone()).await.unwrap();
    down(&rig, 2);
    let other = rig.router.another_router();

    let refused = other.claim_invocations(request.clone()).await;
    up(&rig, 2);
    let again = other.claim_invocations(request).await.unwrap();
    let next = other
        .claim_invocations(claim_request(&registration, STARTS_AT_TWO, 10))
        .await
        .unwrap();

    assert_eq!(calls_of(&first), vec![on_second]);
    assert!(refused_not_executed(&refused), "{refused:?}");
    assert_eq!(again, first);
    assert_eq!(calls_of(&next), vec![on_third]);
}

#[tokio::test]
async fn a_claim_sent_again_after_its_router_restarted_is_refused_while_its_holder_is_down() {
    let rig = gated();
    let registration = rig.workers_kept_off(2);
    rig.router.register(registration.clone()).await.unwrap();
    let on_second = rig.queue_in(2).await;
    rig.queue_in(3).await;
    let request = claim_request(&registration, STARTS_AT_ZERO, 1);
    let first = claimed_by_a_router_that_is_gone(&rig, &request).await;
    down(&rig, 2);
    let restarted = rig.router.another_router();

    let refused = restarted.claim_invocations(request.clone()).await;
    up(&rig, 2);
    let again = restarted.claim_invocations(request).await.unwrap();

    assert_eq!(calls_of(&first), vec![on_second]);
    assert!(refused_not_executed(&refused), "{refused:?}");
    assert_eq!(again, first);
}

#[tokio::test]
async fn a_claim_whose_anchor_shard_is_down_is_refused_and_takes_nothing() {
    let rig = gated();
    let registration = rig.workers_kept_off(0);
    rig.router.register(registration.clone()).await.unwrap();
    let on_third = rig.queue_in(3).await;
    down(&rig, 0);
    let request = claim_request(&registration, STARTS_AT_ZERO, 10);

    let refused = rig.router.claim_invocations(request.clone()).await;
    up(&rig, 0);
    let claimed = rig.router.claim_invocations(request).await.unwrap();

    assert!(refused_not_executed(&refused), "{refused:?}");
    assert_eq!(calls_of(&claimed), vec![on_third]);
}

#[tokio::test]
async fn an_expiry_claim_sent_again_through_another_router_while_its_holder_is_down_is_refused() {
    let rig = gated();
    let on_second = rig.admit_in(2).await;
    rig.admit_in(3).await;
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    let claim = ClaimId::try_from(STARTS_AT_ZERO).unwrap();
    let ttl = Duration::from_secs(30);
    let first = rig
        .router
        .claim_expired(claim.clone(), ExpiryKind::Dispatch, 1, ttl)
        .await
        .unwrap();
    down(&rig, 2);
    let other = rig.router.another_router();

    let refused = other
        .claim_expired(claim.clone(), ExpiryKind::Dispatch, 1, ttl)
        .await;
    up(&rig, 2);
    let again = other
        .claim_expired(claim, ExpiryKind::Dispatch, 1, ttl)
        .await
        .unwrap();

    assert_eq!(
        first
            .iter()
            .map(|entry| entry.subject().clone())
            .collect::<Vec<_>>(),
        vec![ExpirySubject::Call(on_second)]
    );
    assert!(refused_not_executed(&refused), "{refused:?}");
    assert_eq!(again, first);
}
