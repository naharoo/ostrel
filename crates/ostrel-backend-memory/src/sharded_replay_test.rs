//! A claim sent again is answered what it holds, whichever shard holds it: a shard that was down when the claim was
//! first made, and is up and has work when it is sent again, takes nothing under the claim id.

use std::time::Duration;

use ostrel_backend::types::{ClaimId, ExpiryKind, ExpirySubject, Registration, Transition};
use ostrel_backend::{Backend, BackendError, ShardableBackend};
use ostrel_gateway_proto::identifiers::CallId;

use crate::sharded_races_test::{Gated, gated};
use crate::sharded_test::{calls_of, pinned_reg_id, workers};
use crate::state::test_support::{QUEUE_EXPIRES_AT, claim_request, dispatch_to, ts};

/// The id of a claim whose visit order is the shards 2, 3, 0, 1.
pub(crate) const STARTS_AT_TWO: &str = "claim-a";
/// The id of a claim whose visit order is the shards 0, 1, 2, 3.
pub(crate) const STARTS_AT_ZERO: &str = "claim-b";

pub(crate) fn down(rig: &Gated, shard: u16) {
    rig.shard(shard).faults().make_unavailable(u32::MAX);
}

pub(crate) fn up(rig: &Gated, shard: u16) {
    rig.shard(shard).faults().make_unavailable(0);
}

impl Gated {
    /// A registration whose credits are kept on a shard other than `shard`, so that a claim for it does not need
    /// that shard.
    pub(crate) fn workers_kept_off(&self, shard: u16) -> Registration {
        (0..64)
            .map(|number| Registration {
                reg_id: pinned_reg_id(number),
                ..workers()
            })
            .find(|candidate| self.router.shard_of_credits(&candidate.reg_id).get() != shard)
            .unwrap()
    }

    pub(crate) async fn admit_in(&self, shard: u16) -> CallId {
        let call = self.call_in(shard, Vec::new());
        let id = call.call_id;
        self.router.admit(call).await.unwrap();
        id
    }

    pub(crate) async fn queue_in(&self, shard: u16) -> CallId {
        let id = self.admit_in(shard).await;
        let moved = self
            .router
            .dispatch(&id, dispatch_to("workers", ts(QUEUE_EXPIRES_AT)))
            .await
            .unwrap();
        assert!(matches!(moved, Transition::Applied(_)));
        id
    }
}

#[tokio::test]
async fn a_claim_sent_again_is_answered_what_it_took_though_a_shard_it_skipped_has_work_now() {
    let rig = gated();
    let registration = rig.workers_kept_off(2);
    rig.router.register(registration.clone()).await.unwrap();
    let on_third = rig.queue_in(3).await;
    down(&rig, 2);
    let request = claim_request(&registration, STARTS_AT_ZERO, 10);

    let first = rig.router.claim_invocations(request.clone()).await.unwrap();
    up(&rig, 2);
    let on_second = rig.queue_in(2).await;
    let again = rig.router.claim_invocations(request).await.unwrap();
    let next = rig
        .router
        .claim_invocations(claim_request(&registration, STARTS_AT_TWO, 10))
        .await
        .unwrap();

    assert_eq!(calls_of(&first), vec![on_third]);
    assert_eq!(again, first, "the replay answers the original claim");
    assert_eq!(
        calls_of(&next),
        vec![on_second],
        "the replay took nothing of the shard it had skipped"
    );
}

#[tokio::test]
async fn a_claim_sent_again_while_the_shard_holding_its_entries_is_down_is_refused_not_started_elsewhere()
 {
    let rig = gated();
    let registration = rig.workers_kept_off(2);
    rig.router.register(registration.clone()).await.unwrap();
    let on_second = rig.queue_in(2).await;
    let on_third = rig.queue_in(3).await;
    let request = claim_request(&registration, STARTS_AT_TWO, 1);
    let first = rig.router.claim_invocations(request.clone()).await.unwrap();
    let keeper = rig.router.shard_of_credits(&registration.reg_id).get();
    let free = async |rig: &Gated| {
        rig.shard(keeper)
            .free_credits(&[registration.reg_id])
            .await
            .unwrap()[0]
    };
    let free_before = free(&rig).await;
    down(&rig, 2);

    let refused = rig.router.claim_invocations(request.clone()).await;
    let free_after_refusal = free(&rig).await;
    up(&rig, 2);
    let again = rig.router.claim_invocations(request).await.unwrap();
    let next = rig
        .router
        .claim_invocations(claim_request(&registration, STARTS_AT_ZERO, 10))
        .await
        .unwrap();

    assert_eq!(calls_of(&first), vec![on_second]);
    assert!(
        matches!(&refused, Err(error) if error.proves_not_executed()),
        "a shard that may hold the entries gave no answer: {refused:?}"
    );
    assert_eq!(
        free_after_refusal, free_before,
        "the refusal counted nothing"
    );
    assert_eq!(again, first, "the replay answers the original entries");
    assert_eq!(
        calls_of(&next),
        vec![on_third],
        "the refused send took nothing of the other shards"
    );
}

#[tokio::test]
async fn an_expiry_claim_sent_again_while_the_shard_holding_its_entries_is_down_is_refused() {
    let rig = gated();
    let on_second = rig.admit_in(2).await;
    rig.admit_in(3).await;
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    let claim = ClaimId::try_from(STARTS_AT_TWO).unwrap();
    let ttl = Duration::from_secs(30);
    let first = rig
        .router
        .claim_expired(claim.clone(), ExpiryKind::Dispatch, 1, ttl)
        .await
        .unwrap();
    down(&rig, 2);

    let refused = rig
        .router
        .claim_expired(claim.clone(), ExpiryKind::Dispatch, 1, ttl)
        .await;
    up(&rig, 2);
    let again = rig
        .router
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
    assert!(
        matches!(&refused, Err(error) if error.proves_not_executed()),
        "{refused:?}"
    );
    assert_eq!(again, first);
}

#[tokio::test]
async fn an_expiry_claim_is_made_on_the_shards_that_are_up_while_another_is_down() {
    let rig = gated();
    let id = rig.admit_in(3).await;
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    down(&rig, 2);

    let claimed = rig
        .router
        .claim_expired(
            ClaimId::try_from(STARTS_AT_ZERO).unwrap(),
            ExpiryKind::Dispatch,
            10,
            Duration::from_secs(30),
        )
        .await
        .unwrap();

    assert_eq!(claimed.len(), 1);
    assert!(matches!(
        claimed[0].subject(),
        ExpirySubject::Call(call) if *call == id
    ));
}

#[tokio::test]
async fn an_expiry_claim_sent_again_is_answered_what_it_holds_though_a_shard_it_skipped_has_work_now()
 {
    let rig = gated();
    let on_third = rig.admit_in(3).await;
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    down(&rig, 2);
    let claim = ClaimId::try_from(STARTS_AT_ZERO).unwrap();
    let ttl = Duration::from_secs(30);

    let first = rig
        .router
        .claim_expired(claim.clone(), ExpiryKind::Dispatch, 10, ttl)
        .await
        .unwrap();
    up(&rig, 2);
    let on_second = rig.admit_in(2).await;
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    let again = rig
        .router
        .claim_expired(claim, ExpiryKind::Dispatch, 10, ttl)
        .await
        .unwrap();
    let next = rig
        .router
        .claim_expired(
            ClaimId::try_from(STARTS_AT_TWO).unwrap(),
            ExpiryKind::Dispatch,
            10,
            ttl,
        )
        .await
        .unwrap();

    let subjects = |entries: &[ostrel_backend::types::Expired]| -> Vec<ExpirySubject> {
        entries
            .iter()
            .map(|entry| entry.subject().clone())
            .collect()
    };
    assert_eq!(subjects(&first), vec![ExpirySubject::Call(on_third)]);
    assert_eq!(again, first, "the replay answers the claim as it was");
    assert_eq!(
        subjects(&next),
        vec![ExpirySubject::Call(on_second)],
        "the replay hid nothing of the shard it had skipped"
    );
}

#[tokio::test]
async fn an_expiry_claim_sent_again_with_another_batch_is_invalid_whichever_shard_holds_it() {
    let rig = gated();
    rig.admit_in(3).await;
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    let claim = ClaimId::try_from(STARTS_AT_TWO).unwrap();
    let ttl = Duration::from_secs(30);
    rig.router
        .claim_expired(claim.clone(), ExpiryKind::Dispatch, 10, ttl)
        .await
        .unwrap();

    let refused = rig
        .router
        .claim_expired(claim, ExpiryKind::Dispatch, 5, ttl)
        .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}
