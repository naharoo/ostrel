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

mod marks {
    use ostrel_backend::types::{
        AnchorOpening, AnchorOwner, AnchoredClaim, ClaimAnchor, ClaimId, Registration,
    };
    use ostrel_backend::{Backend, CLAIM_REPLAY_WINDOW, ShardIndex, ShardableBackend};
    use ostrel_values::NodeId;

    use super::*;
    use crate::sharded_test::{pinned_reg_id, workers};

    const RETENTION: Duration = CLAIM_REPLAY_WINDOW.saturating_mul(2);
    const LEASE: Duration = Duration::from_secs(30);

    fn claim_of(text: &str) -> AnchoredClaim {
        AnchoredClaim::Invocations(ClaimId::try_from(text).unwrap())
    }

    fn owner() -> AnchorOwner {
        AnchorOwner::of_router(&NodeId::generate())
    }

    async fn opened(shard: &Shard, claim: &AnchoredClaim) -> ClaimAnchor {
        match shard
            .open_claim_anchor(claim, &owner(), LEASE, RETENTION)
            .await
            .unwrap()
        {
            AnchorOpening::Opened(anchor) => anchor,
            AnchorOpening::Occupied => panic!("the mark was occupied"),
        }
    }

    /// What the anchor shard of `text` says of its claim now; asking marks an absent claim open, which the tests
    /// that read twice undo.
    async fn says(rig: &Gated, anchor: u16, text: &str) -> ClaimAnchor {
        opened(rig.shard(anchor), &claim_of(text)).await
    }

    #[tokio::test]
    async fn a_claim_that_took_entries_leaves_its_holder_on_the_anchor_shard() {
        let rig = gated();
        let registration = rig.workers_kept_off(2);
        rig.router.register(registration.clone()).await.unwrap();
        rig.queue_in(2).await;

        rig.router
            .claim_invocations(claim_request(&registration, STARTS_AT_ZERO, 1))
            .await
            .unwrap();

        assert_eq!(
            says(&rig, 0, STARTS_AT_ZERO).await,
            ClaimAnchor::Held(ShardIndex::new(2))
        );
    }

    #[tokio::test]
    async fn a_claim_that_took_nothing_leaves_no_mark() {
        let rig = gated();
        let registration = rig.workers_kept_off(2);
        rig.router.register(registration.clone()).await.unwrap();

        let claimed = rig
            .router
            .claim_invocations(claim_request(&registration, STARTS_AT_ZERO, 1))
            .await
            .unwrap();

        assert_eq!(calls_of(&claimed), vec![]);
        assert_eq!(says(&rig, 0, STARTS_AT_ZERO).await, ClaimAnchor::Absent);
    }

    #[tokio::test]
    async fn a_claim_refused_before_anything_started_leaves_no_mark() {
        let rig = gated();
        let registration = (0..64)
            .map(|number| Registration {
                reg_id: pinned_reg_id(number),
                ..workers()
            })
            .find(|candidate| rig.router.shard_of_credits(&candidate.reg_id).get() == 1)
            .unwrap();
        rig.router.register(registration.clone()).await.unwrap();
        rig.queue_in(2).await;
        down(&rig, 1);

        let refused = rig
            .router
            .claim_invocations(claim_request(&registration, STARTS_AT_ZERO, 1))
            .await;
        up(&rig, 1);

        assert!(refused_not_executed(&refused), "{refused:?}");
        assert_eq!(says(&rig, 0, STARTS_AT_ZERO).await, ClaimAnchor::Absent);
    }

    #[tokio::test]
    async fn a_claim_whose_mark_is_open_is_refused_while_any_shard_gives_no_answer_and_goes_on_when_all_do()
     {
        let rig = gated();
        let registration = rig.workers_kept_off(3);
        rig.router.register(registration.clone()).await.unwrap();
        let on_first = rig.queue_in(1).await;
        rig.shard(0)
            .settle_claim_anchor(
                &claim_of(STARTS_AT_ZERO),
                &owner(),
                ClaimAnchor::Open,
                RETENTION,
            )
            .await
            .unwrap();
        down(&rig, 3);
        let request = claim_request(&registration, STARTS_AT_ZERO, 1);

        let refused = rig.router.claim_invocations(request.clone()).await;
        up(&rig, 3);
        let claimed = rig.router.claim_invocations(request).await.unwrap();

        assert!(refused_not_executed(&refused), "{refused:?}");
        assert_eq!(calls_of(&claimed), vec![on_first]);
        assert_eq!(
            says(&rig, 0, STARTS_AT_ZERO).await,
            ClaimAnchor::Held(ShardIndex::new(1))
        );
    }

    #[tokio::test]
    async fn a_claim_whose_holder_forgot_it_is_claimed_afresh_and_marked_open_until_it_ends() {
        let rig = gated();
        let registration = rig.workers_kept_off(3);
        rig.router.register(registration.clone()).await.unwrap();
        let on_first = rig.queue_in(1).await;
        rig.shard(0)
            .settle_claim_anchor(
                &claim_of(STARTS_AT_ZERO),
                &owner(),
                ClaimAnchor::Held(ShardIndex::new(2)),
                RETENTION,
            )
            .await
            .unwrap();

        let claimed = rig
            .router
            .claim_invocations(claim_request(&registration, STARTS_AT_ZERO, 1))
            .await
            .unwrap();

        assert_eq!(calls_of(&claimed), vec![on_first]);
        assert_eq!(
            says(&rig, 0, STARTS_AT_ZERO).await,
            ClaimAnchor::Held(ShardIndex::new(1))
        );
    }

    #[tokio::test]
    async fn a_mark_that_ended_with_the_replay_window_is_forgotten() {
        let rig = gated();
        rig.shard(0)
            .settle_claim_anchor(
                &claim_of(STARTS_AT_ZERO),
                &owner(),
                ClaimAnchor::Held(ShardIndex::new(2)),
                RETENTION,
            )
            .await
            .unwrap();
        rig.clock.advance(RETENTION).unwrap();

        assert_eq!(says(&rig, 0, STARTS_AT_ZERO).await, ClaimAnchor::Absent);
    }

    #[tokio::test]
    async fn an_expiry_claim_leaves_its_holder_on_the_anchor_shard_and_the_claim_of_invocations_of_that_id_is_apart()
     {
        let rig = gated();
        rig.admit_in(2).await;
        rig.clock.advance(Duration::from_secs(10)).unwrap();
        let claim = ClaimId::try_from(STARTS_AT_ZERO).unwrap();

        rig.router
            .claim_expired(
                claim.clone(),
                ExpiryKind::Dispatch,
                1,
                Duration::from_secs(30),
            )
            .await
            .unwrap();

        assert_eq!(
            opened(
                rig.shard(0),
                &AnchoredClaim::Expired(ExpiryKind::Dispatch, claim)
            )
            .await,
            ClaimAnchor::Held(ShardIndex::new(2))
        );
        assert_eq!(says(&rig, 0, STARTS_AT_ZERO).await, ClaimAnchor::Absent);
    }
}

mod owners {
    use std::sync::Arc;

    use ostrel_backend::ManualClock;
    use ostrel_backend::conformance::claim_anchor as scenario;

    use crate::MemoryBackend;
    use crate::state::test_support::ts;

    fn shard() -> (MemoryBackend, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::new(ts(1_000)));
        (MemoryBackend::new(Arc::<ManualClock>::clone(&clock)), clock)
    }

    macro_rules! scenario_test {
        ($name:ident) => {
            #[tokio::test]
            async fn $name() {
                let (shard, clock) = shard();
                scenario::$name(&shard, &clock).await.unwrap();
            }
        };
    }

    scenario_test!(a_mark_in_the_lease_of_another_owner_is_occupied_and_unchanged);
    scenario_test!(the_owner_that_opens_its_mark_again_finds_it_open_and_keeps_it);
    scenario_test!(a_settle_by_an_owner_that_does_not_hold_the_mark_changes_nothing);
    scenario_test!(a_mark_whose_lease_has_passed_is_taken_over_and_its_late_settle_changes_nothing);
    scenario_test!(an_owner_whose_lease_has_passed_settles_its_mark_while_no_one_has_taken_it);
    scenario_test!(a_mark_over_a_settled_one_answers_it_and_is_occupied_until_its_owner_settles);
    scenario_test!(a_mark_that_was_removed_and_one_whose_retention_has_passed_are_free_to_open);
}
