//! The router of shards against shards that are memory Backends on one clock, which the tests move together.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    Admission, AttemptResult, CallFilter, CallSelector, CallSummary, CancelRequest, CancelResult,
    Channel, ClaimContinuation, ClaimId, Claimed, Completion, Deregistration, DispatchedClaim,
    Event, EventStream, ExpiryId, ExpiryKind, ExpirySubject, LeaseState, LocalClaim, NewCall, Next,
    NodeInfo, NotClaimed, Page, Paged, QueueGroup, RegFilter, RegRenewal, Registration,
    SamplerLease, Transition, WaitAnswer, WaitEntry,
};
use ostrel_backend::{
    Backend, BackendError, ManualClock, ShardCount, ShardIndex, ShardableBackend, ShardedBackend,
    ShardedBackendError, SlotMap,
};
use ostrel_gateway_proto::identifiers::{CallId, Slot};
use ostrel_values::NodeId;

use crate::MemoryBackend;
use crate::state::test_support::{
    DEDUP_KEY, DEDUP_SCOPE, QUEUE_EXPIRES_AT, claim_request, create, dispatch_to, drain,
    idempotent_call, new_call, registration, ts,
};

pub(crate) struct Rig {
    pub(crate) router: ShardedBackend<MemoryBackend>,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) map: SlotMap,
}

pub(crate) fn rig(shards: u16) -> Rig {
    let clock = Arc::new(ManualClock::new(ts(1_000)));
    let map = SlotMap::new(ShardCount::new(shards).unwrap());
    let backends = (0..shards)
        .map(|_| MemoryBackend::new(Arc::<ManualClock>::clone(&clock)))
        .collect();
    Rig {
        router: ShardedBackend::new(map, backends).unwrap(),
        clock,
        map,
    }
}

fn page(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

pub(crate) fn calls_of(claimed: &Claimed) -> Vec<CallId> {
    claimed
        .invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.call_id)
        .collect()
}

fn listed(paged: &Paged<CallSummary>) -> Vec<CallId> {
    paged.items.iter().map(|call| call.call_id).collect()
}

impl Rig {
    pub(crate) fn shard(&self, index: u16) -> &MemoryBackend {
        self.router.shard(ShardIndex::new(index)).unwrap()
    }

    pub(crate) fn slot_in(&self, shard: u16) -> Slot {
        let first = self.map.slots_of(ShardIndex::new(shard)).unwrap().start;
        Slot::new(first).unwrap()
    }

    pub(crate) fn call_in(&self, shard: u16) -> NewCall {
        let mut call = new_call(&create(), ts(1_000_000));
        call.call_id = call.call_id.with_slot(self.slot_in(shard));
        call.record.call_id = call.call_id.to_string();
        call
    }

    async fn admit_in(&self, shard: u16) -> CallId {
        let call = self.call_in(shard);
        let id = call.call_id;
        let admission = self.router.admit(call).await.unwrap();
        assert!(matches!(admission, Admission::Admitted { .. }));
        id
    }

    async fn queue_in(&self, shard: u16) -> CallId {
        let id = self.admit_in(shard).await;
        let moved = self
            .router
            .dispatch(&id, dispatch_to("workers", ts(QUEUE_EXPIRES_AT)))
            .await
            .unwrap();
        assert!(matches!(moved, Transition::Applied(_)));
        id
    }

    async fn events_of(&self, channels: &[Channel]) -> EventStream {
        self.router.subscribe(channels).await.unwrap()
    }
}

/// The id of the registration of [`workers`], fixed so that the shard that keeps its credits is the same on every run.
pub(crate) fn pinned_reg_id(number: u64) -> ostrel_gateway_proto::identifiers::RegId {
    format!("r_0192f8a4-7b3c-7d2e-9f10-{number:012x}")
        .parse()
        .unwrap()
}

pub(crate) fn workers() -> Registration {
    Registration {
        reg_id: pinned_reg_id(0),
        ..registration("s1", "workers", &[create()])
    }
}

#[test]
fn a_router_needs_one_backend_for_every_shard_of_its_map() {
    let clock = Arc::new(ManualClock::new(ts(1_000)));
    let map = SlotMap::new(ShardCount::new(4).unwrap());
    let backends = (0..3)
        .map(|_| MemoryBackend::new(Arc::<ManualClock>::clone(&clock)))
        .collect();

    let error = ShardedBackend::new(map, backends).err().unwrap();

    assert_eq!(
        error,
        ShardedBackendError::ShardCount {
            expected: 4,
            found: 3
        }
    );
}

#[tokio::test]
async fn a_call_is_admitted_to_the_shard_of_its_slot_and_to_no_other() {
    let rig = rig(4);

    for shard in 0..4 {
        let id = rig.admit_in(shard).await;

        for held_by in 0..4 {
            assert_eq!(
                rig.shard(held_by).call(&id).await.unwrap().is_some(),
                held_by == shard,
                "call of shard {shard} on shard {held_by}"
            );
        }
        assert!(rig.router.call(&id).await.unwrap().is_some());
    }
}

#[tokio::test]
async fn a_call_of_the_last_shard_is_dispatched_claimed_and_completed_through_the_router() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let id = rig.queue_in(3).await;

    let claimed = rig
        .router
        .claim_invocations(claim_request(&registration, "claim-b", 10))
        .await
        .unwrap();
    let invocation = claimed.invocations.first().unwrap();
    let completion = rig
        .router
        .complete(
            &invocation.attempt_ref,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    assert_eq!(calls_of(&claimed), vec![id]);
    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    assert!(rig.shard(3).result(&id).await.unwrap().is_some());
}

#[tokio::test]
async fn a_claim_visits_the_shards_from_the_one_its_id_names_and_stops_at_the_first_with_work() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let on_first = rig.queue_in(1).await;
    let on_third = rig.queue_in(3).await;

    let from_two = rig
        .router
        .claim_invocations(claim_request(&registration, "claim-a", 10))
        .await
        .unwrap();
    let from_zero = rig
        .router
        .claim_invocations(claim_request(&registration, "claim-b", 10))
        .await
        .unwrap();
    let nothing_left = rig
        .router
        .claim_invocations(claim_request(&registration, "claim-c", 10))
        .await
        .unwrap();

    assert_eq!(calls_of(&from_two), vec![on_third]);
    assert_eq!(calls_of(&from_zero), vec![on_first]);
    assert_eq!(calls_of(&nothing_left), Vec::<CallId>::new());
    assert!(!nothing_left.passed_over);
    assert_eq!(nothing_left.continuation, None);
}

#[tokio::test]
async fn a_claim_sent_again_after_a_lost_answer_gets_the_invocations_the_first_one_took() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    rig.queue_in(1).await;
    rig.queue_in(3).await;
    let request = claim_request(&registration, "claim-a", 10);

    let first = rig.router.claim_invocations(request.clone()).await.unwrap();
    let again = rig.router.claim_invocations(request).await.unwrap();

    assert_eq!(first.invocations.len(), 1);
    assert_eq!(again, first);
}

#[tokio::test]
async fn a_registration_is_made_on_every_shard_and_removed_from_every_shard() {
    let rig = rig(4);
    let registration = workers();

    let reg_id = rig.router.register(registration.clone()).await.unwrap();

    assert_eq!(reg_id, registration.reg_id);
    for shard in 0..4 {
        let listed = rig
            .shard(shard)
            .registrations(RegFilter::default(), page(10))
            .await
            .unwrap();
        assert_eq!(listed.items.len(), 1, "shard {shard}");
    }
    assert_eq!(
        rig.router.deregister(&registration.reg_id).await.unwrap(),
        Deregistration::Removed
    );
    assert_eq!(
        rig.router.deregister(&registration.reg_id).await.unwrap(),
        Deregistration::Absent
    );
    for shard in 0..4 {
        let listed = rig
            .shard(shard)
            .registrations(RegFilter::default(), page(10))
            .await
            .unwrap();
        assert!(listed.items.is_empty(), "shard {shard}");
    }
}

#[tokio::test]
async fn a_renewal_is_answered_once_for_every_registration_and_members_count_each_once() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();

    let renewed = rig
        .router
        .renew(
            &registration.session_id,
            &[RegRenewal {
                reg_id: registration.reg_id,
                advertised_credits: 2,
            }],
        )
        .await
        .unwrap();
    let members = rig
        .router
        .members(&create(), &registration.node_id)
        .await
        .unwrap();

    assert_eq!(renewed.len(), 1);
    assert!(matches!(renewed[0], LeaseState::Ok { .. }));
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].live_registrations, 1);
    assert_eq!(members[0].advertised_credits, 2);
}

#[tokio::test]
async fn a_node_and_the_sampler_lease_live_on_the_home_shard_alone() {
    let rig = rig(4);
    let node = NodeInfo {
        node_id: NodeId::generate(),
        version: "1.0.0".to_owned(),
        started_at: ts(1_000),
        counts: None,
        lease_ends_at: None,
    };

    rig.router
        .node_heartbeat(&node, Duration::from_micros(500))
        .await
        .unwrap();
    let lease = rig
        .router
        .acquire_sampler(&node.node_id, Duration::from_micros(500))
        .await
        .unwrap();

    assert_eq!(lease, SamplerLease::Held);
    assert_eq!(rig.router.nodes().await.unwrap().len(), 1);
    assert_eq!(rig.shard(0).nodes().await.unwrap().len(), 1);
    for shard in 1..4 {
        assert!(
            rig.shard(shard).nodes().await.unwrap().is_empty(),
            "shard {shard}"
        );
    }
}

#[tokio::test]
async fn the_time_of_the_router_is_the_time_of_the_home_shard() {
    let rig = rig(4);

    assert_eq!(rig.router.now().await.unwrap(), ts(1_000));
    rig.clock.advance(Duration::from_micros(250)).unwrap();
    assert_eq!(rig.router.now().await.unwrap(), ts(1_250));
}

#[tokio::test]
async fn a_subscription_to_a_call_hears_what_happens_to_it_on_its_shard() {
    let rig = rig(4);
    let call = rig.call_in(2);
    let id = call.call_id;
    let mut events = rig.events_of(&[Channel::Call(id)]).await;

    rig.router.admit(call).await.unwrap();
    rig.router
        .dispatch(&id, dispatch_to("workers", ts(QUEUE_EXPIRES_AT)))
        .await
        .unwrap();

    let heard = drain(&mut events);
    assert!(matches!(heard.first(), Some(Event::CallChanged { .. })));
    assert!(
        heard
            .iter()
            .all(|event| matches!(event, Event::CallChanged { call_id, .. } if *call_id == id))
    );
}

#[tokio::test]
async fn a_membership_change_is_heard_once_though_every_shard_registers() {
    let rig = rig(4);
    let mut events = rig.events_of(&[Channel::Membership]).await;

    rig.router.register(workers()).await.unwrap();

    assert_eq!(drain(&mut events).len(), 1);
}

#[tokio::test]
async fn an_enqueue_on_any_shard_is_heard_by_a_subscription_to_the_queue() {
    let rig = rig(4);
    let queue = Channel::Queue {
        op: create(),
        group: QueueGroup::Group("workers".parse().unwrap()),
    };
    let mut events = rig.events_of(std::slice::from_ref(&queue)).await;

    rig.queue_in(3).await;
    rig.queue_in(1).await;

    assert_eq!(drain(&mut events).len(), 2);
}

#[tokio::test]
async fn a_notice_sent_on_a_channel_reaches_its_subscribers_once() {
    let rig = rig(4);
    let queue = Channel::Queue {
        op: create(),
        group: QueueGroup::Unassigned,
    };
    let mut events = rig.events_of(std::slice::from_ref(&queue)).await;
    let event = Event::Enqueued {
        op: create(),
        group: QueueGroup::Unassigned,
    };

    rig.router
        .notify(queue.clone(), event.clone())
        .await
        .unwrap();

    assert_eq!(drain(&mut events), vec![event]);
}

#[tokio::test]
async fn an_empty_subscription_is_refused_as_a_shard_refuses_it() {
    let rig = rig(4);

    let refused = rig.router.subscribe(&[]).await.err().unwrap();
    let alone = rig.shard(0).subscribe(&[]).await.err().unwrap();

    assert_eq!(refused.to_string(), alone.to_string());
}

#[tokio::test]
async fn the_calls_in_flight_of_every_shard_are_counted() {
    let rig = rig(4);
    rig.admit_in(1).await;
    rig.admit_in(3).await;
    rig.admit_in(3).await;

    let counts = rig.router.cluster_counts().await.unwrap();

    assert_eq!(counts.calls_in_flight.get(&create()), Some(&3));
}

#[tokio::test]
async fn a_listing_of_calls_merges_the_shards_in_the_order_of_their_ids_and_pages_through_them() {
    let rig = rig(4);
    let mut ids = [
        rig.admit_in(2).await,
        rig.admit_in(0).await,
        rig.admit_in(3).await,
    ];
    ids.sort();

    let first = rig
        .router
        .calls(CallFilter::default(), page(2))
        .await
        .unwrap();
    let second = rig
        .router
        .calls(
            CallFilter::default(),
            Page {
                after: first.next.clone(),
                limit: NonZeroU32::new(2).unwrap(),
            },
        )
        .await
        .unwrap();

    assert_eq!(listed(&first), ids[..2].to_vec());
    assert!(first.next.is_some());
    assert_eq!(listed(&second), ids[2..].to_vec());
    assert_eq!(second.next, None);
}

#[tokio::test]
async fn a_listing_continued_from_a_cursor_of_no_listing_is_invalid() {
    let rig = rig(4);

    let refused = rig
        .router
        .calls(
            CallFilter::default(),
            Page {
                after: Some("not-a-cursor".try_into().unwrap()),
                limit: NonZeroU32::new(2).unwrap(),
            },
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_batch_of_waits_is_answered_in_the_order_of_its_entries_though_its_calls_are_on_other_shards()
 {
    let rig = rig(4);
    let waiting = rig.admit_in(3).await;
    let unknown = CallId::generate().with_slot(rig.slot_in(0));
    let until = ts(500_000);

    let answers = rig
        .router
        .wait(&[
            WaitEntry {
                call: waiting,
                until,
                recheck_at: None,
            },
            WaitEntry {
                call: unknown,
                until,
                recheck_at: None,
            },
        ])
        .await
        .unwrap();

    assert_eq!(answers.len(), 2);
    assert!(matches!(answers[0], WaitAnswer::Applied(_)));
    assert!(matches!(answers[1], WaitAnswer::Stale { .. }));
}

#[tokio::test]
async fn an_empty_batch_of_waits_is_refused_whole() {
    let rig = rig(4);

    let refused = rig.router.wait(&[]).await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_call_with_a_key_is_found_by_its_key_on_the_shard_of_the_key() {
    let rig = rig(4);
    let mut call = idempotent_call(&create(), ts(1_000_000), 7);
    let key_slot = call.dedup.as_ref().unwrap().slot();
    call.call_id = call.call_id.with_slot(key_slot);
    call.record.call_id = call.call_id.to_string();
    let id = call.call_id;
    rig.router.admit(call).await.unwrap();
    let home = rig.map.shard_of(key_slot).get();

    let record = rig
        .router
        .dedup_record(&create(), DEDUP_SCOPE, DEDUP_KEY)
        .await
        .unwrap();
    let cancelled = rig
        .router
        .cancel(
            CallSelector::IdempotencyKey {
                op: create(),
                scope: DEDUP_SCOPE.to_owned(),
                key: DEDUP_KEY.to_owned(),
            },
            CancelRequest {
                reason: "no longer wanted".to_owned(),
                by: "tests".to_owned(),
            },
        )
        .await
        .unwrap();

    assert_eq!(record.map(|record| record.call_id), Some(id));
    assert!(rig.shard(home).call(&id).await.unwrap().is_some());
    assert!(
        matches!(&cancelled, CancelResult::Finished { call_id, .. } if *call_id == id),
        "{cancelled:?}"
    );
}

#[tokio::test]
async fn an_expiry_is_claimed_from_its_shard_and_acknowledged_there() {
    let rig = rig(4);
    let id = rig.admit_in(2).await;
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    let claim = ClaimId::try_from("reaper-1").unwrap();
    let ttl = Duration::from_millis(50);

    let claimed = rig
        .router
        .claim_expired(claim.clone(), ExpiryKind::Dispatch, 10, ttl)
        .await
        .unwrap();
    let ids: Vec<_> = claimed.iter().map(|expired| expired.id().clone()).collect();
    rig.router
        .ack_expired(ExpiryKind::Dispatch, &claim, &ids)
        .await
        .unwrap();
    rig.router
        .release_expired(ExpiryKind::Dispatch, &claim)
        .await
        .unwrap();
    let again = rig
        .router
        .claim_expired(
            ClaimId::try_from("reaper-2").unwrap(),
            ExpiryKind::Dispatch,
            10,
            ttl,
        )
        .await
        .unwrap();

    assert_eq!(claimed.len(), 1);
    assert!(matches!(
        claimed[0].subject(),
        ExpirySubject::Call(call) if *call == id
    ));
    assert_eq!(again.len(), 0);
}

#[tokio::test]
async fn an_acknowledgement_of_an_id_no_shard_gave_is_invalid() {
    let rig = rig(4);

    let refused = rig
        .router
        .ack_expired(
            ExpiryKind::Dispatch,
            &ClaimId::try_from("reaper-1").unwrap(),
            &[ExpiryId::try_from("no-shard").unwrap()],
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_router_of_one_shard_answers_what_the_shard_answers_and_wraps_no_id() {
    let rig = rig(1);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    rig.queue_in(0).await;

    let claimed = rig
        .router
        .claim_invocations(claim_request(&registration, "claim-a", 10))
        .await
        .unwrap();

    assert_eq!(claimed.invocations.len(), 1);
    assert_eq!(claimed.continuation, None);
    assert_eq!(rig.router.capabilities(), rig.shard(0).capabilities());
}

#[tokio::test]
async fn the_capabilities_of_the_router_are_what_every_shard_has() {
    let rig = rig(4);

    assert_eq!(rig.router.capabilities(), rig.shard(0).capabilities());
}

#[tokio::test]
async fn the_layout_version_is_the_one_every_shard_has() {
    let rig = rig(4);

    assert_eq!(
        rig.router.layout_version().await.unwrap(),
        rig.shard(0).layout_version().await.unwrap()
    );
}

#[tokio::test]
async fn shards_of_different_layouts_are_refused_with_the_layout_of_each() {
    let rig = rig(4);
    rig.shard(1).migrate(4).await.unwrap();

    let refused = rig.router.layout_version().await;

    assert!(
        matches!(&refused, Err(BackendError::Invalid { detail })
            if detail == "the shards do not share one layout: shard 0 has none, shard 1 has layout 4, shard 2 has none, shard 3 has none"),
        "{refused:?}"
    );
}

mod quotas_across_shards {
    use ostrel_backend::types::{
        Placement, QuotaCheck, QuotaReservation, QuotaTerms, Reserved, SweepKind,
    };
    use ostrel_backend::{Backend, RESERVATION_LEASE};

    use super::*;
    use crate::state::test_support::{rate_check, slots_check};

    fn limited(rig: &Rig, shard: u16, quotas: Vec<QuotaCheck>) -> NewCall {
        let mut call = rig.call_in(shard);
        call.quotas = quotas;
        call
    }

    fn the_slot() -> QuotaCheck {
        slots_check("per-client", "client-a", 1)
    }

    fn throttled(quota: &str, retry_after: Duration) -> Admission {
        Admission::Throttled {
            quota: quota.to_owned(),
            retry_after,
        }
    }

    async fn end(rig: &Rig, call: CallId) {
        rig.router
            .cancel(
                CallSelector::CallId(call),
                CancelRequest {
                    reason: "done".to_owned(),
                    by: "tests".to_owned(),
                },
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_slot_taken_by_a_call_of_one_shard_refuses_a_call_of_another_and_its_end_frees_it() {
        let rig = rig(4);
        let first = limited(&rig, 0, vec![the_slot()]);
        let first_id = first.call_id;
        assert!(matches!(
            rig.router.admit(first).await.unwrap(),
            Admission::Admitted { .. }
        ));

        let rival = limited(&rig, 3, vec![the_slot()]);
        assert_eq!(
            rig.router.admit(rival.clone()).await.unwrap(),
            throttled("per-client", Duration::ZERO),
            "a call of another shard does not pass the one slot"
        );
        assert!(
            rig.router.call(&rival.call_id).await.unwrap().is_none(),
            "a call that was throttled is stored nowhere"
        );

        end(&rig, first_id).await;
        assert!(matches!(
            rig.router.admit(rival).await.unwrap(),
            Admission::Admitted { .. }
        ));
    }

    #[tokio::test]
    async fn the_slot_of_a_call_whose_confirmation_was_lost_is_kept_when_its_lease_lapses() {
        let rig = rig(4);
        let call = limited(&rig, 1, vec![the_slot()]);
        let terms = QuotaTerms::of(&the_slot()).unwrap();
        let enforcing = rig
            .router
            .shard(rig.router.shard_of_quota(&terms.key_hash()))
            .unwrap();
        assert_eq!(
            enforcing
                .reserve_quota(QuotaReservation {
                    terms,
                    holder: call.call_id,
                    request: ostrel_backend::types::ReservationRequestId::new("test", 0),
                    lease: RESERVATION_LEASE,
                })
                .await
                .unwrap(),
            Reserved::Taken
        );
        let mut unquotaed = call.clone();
        unquotaed.quotas = Vec::new();
        rig.shard(1).admit(unquotaed).await.unwrap();
        rig.clock.advance(RESERVATION_LEASE).unwrap();

        let rival = limited(&rig, 2, vec![the_slot()]);
        assert_eq!(
            rig.router.admit(rival).await.unwrap(),
            throttled("per-client", Duration::ZERO),
            "the call exists, so its lapsed reservation is confirmed and not taken back"
        );
        assert_eq!(rig.router.reclaimed_reservations(), 0);
    }

    #[tokio::test]
    async fn a_refusal_by_a_slot_of_another_shard_leaves_the_rate_it_was_checked_against_whole() {
        let rig = rig(4);
        let rate = rate_check("per-tenant", "acme", 1.0, 1);
        let held = limited(&rig, 0, vec![the_slot()]);
        rig.router.admit(held).await.unwrap();

        let refused = limited(&rig, 2, vec![rate.clone(), the_slot()]);
        assert_eq!(
            rig.router.admit(refused).await.unwrap(),
            throttled("per-client", Duration::ZERO)
        );

        let next = limited(&rig, 3, vec![rate]);
        assert!(
            matches!(
                rig.router.admit(next).await.unwrap(),
                Admission::Admitted { .. }
            ),
            "the refused call left the one token of the rate where it was"
        );
    }

    #[tokio::test]
    async fn a_reservation_of_a_call_that_was_never_admitted_is_taken_back_once_whoever_asks() {
        let rig = rig(4);
        let ghost = rig.call_in(1).call_id;
        let terms = QuotaTerms::of(&the_slot()).unwrap();
        rig.router
            .shard(rig.router.shard_of_quota(&terms.key_hash()))
            .unwrap()
            .reserve_quota(QuotaReservation {
                terms,
                holder: ghost,
                request: ostrel_backend::types::ReservationRequestId::new("test", 0),
                lease: RESERVATION_LEASE,
            })
            .await
            .unwrap();
        rig.clock.advance(RESERVATION_LEASE).unwrap();

        let rival = limited(&rig, 2, vec![the_slot()]);
        assert!(matches!(
            rig.router.admit(rival).await.unwrap(),
            Admission::Admitted { .. }
        ));
        assert_eq!(rig.router.reclaimed_reservations(), 1);
    }

    #[tokio::test]
    async fn a_clone_of_the_router_counts_what_the_original_reclaims_and_holds_the_same_shards() {
        let rig = rig(4);
        let watcher = rig.router.clone();
        let ghost = rig.call_in(1).call_id;
        let terms = QuotaTerms::of(&the_slot()).unwrap();
        rig.router
            .shard(rig.router.shard_of_quota(&terms.key_hash()))
            .unwrap()
            .reserve_quota(QuotaReservation {
                terms,
                holder: ghost,
                request: ostrel_backend::types::ReservationRequestId::new("test", 0),
                lease: RESERVATION_LEASE,
            })
            .await
            .unwrap();
        rig.clock.advance(RESERVATION_LEASE).unwrap();
        let rival = limited(&rig, 2, vec![the_slot()]);
        assert!(matches!(
            rig.router.admit(rival).await.unwrap(),
            Admission::Admitted { .. }
        ));

        assert_eq!(watcher.reclaimed_reservations(), 1);
        assert!(std::ptr::eq(
            watcher.shard(ShardIndex::new(2)).unwrap(),
            rig.router.shard(ShardIndex::new(2)).unwrap()
        ));
    }

    async fn reserve(rig: &Rig, holder: CallId) -> QuotaTerms {
        let terms = QuotaTerms::of(&the_slot()).unwrap();
        let enforcing = rig
            .router
            .shard(rig.router.shard_of_quota(&terms.key_hash()))
            .unwrap();
        assert_eq!(
            enforcing
                .reserve_quota(QuotaReservation {
                    terms: terms.clone(),
                    holder,
                    request: ostrel_backend::types::ReservationRequestId::new("test", 0),
                    lease: RESERVATION_LEASE,
                })
                .await
                .unwrap(),
            Reserved::Taken
        );
        terms
    }

    #[tokio::test]
    async fn the_admission_of_a_call_whose_reservation_was_taken_back_is_refused_for_good() {
        let rig = rig(4);
        let late = limited(&rig, 1, vec![the_slot()]);
        reserve(&rig, late.call_id).await;
        rig.clock.advance(RESERVATION_LEASE).unwrap();
        let rival = limited(&rig, 2, vec![the_slot()]);
        assert!(matches!(
            rig.router.admit(rival).await.unwrap(),
            Admission::Admitted { .. }
        ));
        assert_eq!(
            rig.router.reclaimed_reservations(),
            1,
            "the place of the call that never arrived was taken back"
        );

        let mut unquotaed = late.clone();
        unquotaed.quotas = Vec::new();
        let refused = rig
            .shard(1)
            .admit_placed(unquotaed, Placement::Reserved)
            .await;
        assert!(
            matches!(refused, Err(BackendError::Conflict { .. })),
            "a late admission must not run outside the quota: {refused:?}"
        );
    }

    #[tokio::test]
    async fn the_sweep_of_registrations_answers_what_it_deleted_though_its_budget_ran_out_before_the_home_shard()
     {
        let rig = rig(4);
        rig.router.register(workers()).await.unwrap();
        assert_eq!(
            rig.router.sweep(SweepKind::Registrations, 1).await.unwrap(),
            0,
            "a registration whose lease has not lapsed is left alone, and the next sweep starts at the second shard"
        );
        rig.clock.advance(Duration::from_secs(1)).unwrap();

        assert_eq!(
            rig.router.sweep(SweepKind::Registrations, 1).await.unwrap(),
            1
        );
    }

    #[tokio::test]
    async fn the_sweep_of_quotas_takes_back_the_lapsed_place_of_a_call_that_never_arrived() {
        let rig = rig(4);
        let ghost = rig.call_in(1).call_id;
        reserve(&rig, ghost).await;
        assert_eq!(
            rig.router.sweep(SweepKind::Quotas, 10).await.unwrap(),
            0,
            "a place whose lease has not lapsed is left alone"
        );
        rig.clock.advance(RESERVATION_LEASE).unwrap();

        assert_eq!(rig.router.sweep(SweepKind::Quotas, 10).await.unwrap(), 1);
        assert_eq!(rig.router.reclaimed_reservations(), 1);
        let rival = limited(&rig, 2, vec![the_slot()]);
        assert!(matches!(
            rig.router.admit(rival).await.unwrap(),
            Admission::Admitted { .. }
        ));
    }

    #[tokio::test]
    async fn a_place_asked_for_by_two_requests_is_kept_until_both_have_given_it_up() {
        let rig = rig(4);
        let holder = rig.call_in(1).call_id;
        let terms = reserve(&rig, holder).await;
        let enforcing = rig
            .router
            .shard(rig.router.shard_of_quota(&terms.key_hash()))
            .unwrap();
        let again = enforcing
            .reserve_quota(QuotaReservation {
                terms: terms.clone(),
                holder,
                request: ostrel_backend::types::ReservationRequestId::new("test", 1),
                lease: RESERVATION_LEASE,
            })
            .await
            .unwrap();
        assert_eq!(again, Reserved::Taken);

        assert!(
            !enforcing
                .release_quota(
                    terms.key_hash(),
                    &holder,
                    &ostrel_backend::types::ReservationRequestId::new("test", 1)
                )
                .await
                .unwrap()
        );
        let rival = limited(&rig, 2, vec![the_slot()]);
        assert_eq!(
            rig.router.admit(rival.clone()).await.unwrap(),
            throttled("per-client", Duration::ZERO),
            "one request gave up its claim, the other still holds the place"
        );
        assert!(
            enforcing
                .release_quota(
                    terms.key_hash(),
                    &holder,
                    &ostrel_backend::types::ReservationRequestId::new("test", 0)
                )
                .await
                .unwrap()
        );
        assert!(matches!(
            rig.router.admit(rival).await.unwrap(),
            Admission::Admitted { .. }
        ));
    }

    #[tokio::test]
    async fn a_repeated_admission_of_a_call_with_a_quota_takes_nothing_more() {
        let rig = rig(4);
        let rate = rate_check("per-tenant", "acme", 1.0, 1);
        let call = limited(&rig, 2, vec![rate, the_slot()]);
        let first = rig.router.admit(call.clone()).await.unwrap();

        let again = rig.router.admit(call).await.unwrap();

        let Admission::Admitted {
            call_id,
            admitted_at,
            deadline,
            ..
        } = first
        else {
            panic!("the first admission is not admitted: {first:?}");
        };
        assert_eq!(
            again,
            Admission::Admitted {
                call_id,
                made: ostrel_backend::types::Made::Replay,
                admitted_at,
                deadline,
            }
        );
    }
}

pub(crate) fn local_claim(registration: &Registration, claim_id: &str) -> LocalClaim {
    LocalClaim {
        claim_id: ClaimId::try_from(claim_id).unwrap(),
        reg_id: registration.reg_id,
        session_id: registration.session_id.clone(),
        node_id: registration.node_id,
        lease_ttl: crate::state::test_support::LEASE_TTL,
    }
}

impl Rig {
    pub(crate) async fn combined(
        &self,
        call: &CallId,
        registration: &Registration,
        claim_id: &str,
    ) -> DispatchedClaim {
        self.router
            .dispatch_and_claim(
                call,
                dispatch_to("workers", ts(QUEUE_EXPIRES_AT)),
                local_claim(registration, claim_id),
            )
            .await
            .unwrap()
    }
}

pub(crate) fn because(answer: &DispatchedClaim) -> NotClaimed {
    match answer {
        DispatchedClaim::Dispatched { because, .. } => *because,
        DispatchedClaim::Claimed { .. } => panic!("the step claimed the call"),
    }
}

pub(crate) fn is_claimed(answer: &DispatchedClaim) -> bool {
    matches!(answer, DispatchedClaim::Claimed { .. })
}

#[tokio::test]
async fn the_credits_of_a_registration_are_not_exceeded_by_steps_that_land_on_different_shards() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let mut calls = Vec::new();
    for shard in 0..4 {
        calls.push(rig.admit_in(shard).await);
    }

    let mut answers = Vec::new();
    for (at, call) in calls.iter().enumerate() {
        answers.push(
            rig.combined(call, &registration, &format!("claim-{at}"))
                .await,
        );
    }

    let claimed = answers.iter().filter(|answer| is_claimed(answer)).count();
    assert_eq!(claimed, 3, "the registration advertised three credits");
    let refused: Vec<NotClaimed> = answers
        .into_iter()
        .filter(|answer| !is_claimed(answer))
        .map(|answer| because(&answer))
        .collect();
    assert_eq!(refused, vec![NotClaimed::NoCredits]);
}

#[tokio::test]
async fn a_step_that_claims_nothing_keeps_the_credit_it_was_given_on_every_shard() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let mut queued = Vec::new();
    for shard in 0..4 {
        let id = rig.admit_in(shard).await;
        let moved = rig
            .router
            .dispatch(&id, dispatch_to("elsewhere", ts(QUEUE_EXPIRES_AT)))
            .await
            .unwrap();
        assert!(matches!(moved, Transition::Applied(_)));
        queued.push(id);
    }

    for (at, call) in queued.iter().enumerate() {
        let answer = rig
            .combined(call, &registration, &format!("stale-{at}"))
            .await;
        assert_eq!(because(&answer), NotClaimed::CallNotAdmitted);
    }
    let mut claimed = 0;
    for shard in 0..4 {
        let call = rig.admit_in(shard).await;
        let answer = rig
            .combined(&call, &registration, &format!("real-{shard}"))
            .await;
        claimed += usize::from(is_claimed(&answer));
    }

    assert_eq!(claimed, 3);
}

#[tokio::test]
async fn the_free_credits_count_what_claims_on_every_shard_used() {
    let rig = rig(4);
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let stepped = rig.admit_in(1).await;
    let _unclaimed = rig.queue_in(2).await;
    let key = (create(), registration.group.clone());
    assert!(is_claimed(
        &rig.combined(&stepped, &registration, "step-1").await
    ));

    let claimed = rig
        .router
        .claim_invocations(claim_request(&registration, "claim-1", 1))
        .await
        .unwrap();
    let counts = rig.router.cluster_counts().await.unwrap();
    let members = rig
        .router
        .members(&create(), &registration.node_id)
        .await
        .unwrap();

    assert_eq!(claimed.invocations.len(), 1);
    assert_eq!(counts.free_credits.get(&key), Some(&1));
    assert_eq!(
        members[0].advertised_credits, 3,
        "advertised credits are what the node last said"
    );
}

mod contracts_across_shards {
    use std::collections::BTreeSet;

    use ostrel_backend::types::{
        ContractDeletion, PutRevision, RevisionNumber, RevisionWrite, Seq,
    };
    use ostrel_gateway_proto::identifiers::ContractPackage;

    use super::*;

    fn orders() -> ContractPackage {
        "acme.orders.v1".parse().unwrap()
    }

    fn pushed() -> RevisionWrite {
        RevisionWrite {
            package: orders(),
            content_hash: format!("sha256:{:1<64}", "").parse().unwrap(),
            descriptor_set: Bytes::from_static(b"one"),
            pushed_by: "admin".to_owned(),
            forced: false,
            change_summary: String::new(),
        }
    }

    fn the_ops() -> BTreeSet<ostrel_gateway_proto::identifiers::OpId> {
        BTreeSet::from([create()])
    }

    fn seq(number: u64) -> Seq {
        Seq::from(number)
    }

    async fn a_contract_with_a_call_on_another_shard() -> Rig {
        let rig = rig(4);
        rig.router.put_revision(pushed(), seq(0)).await.unwrap();
        rig.admit_in(2).await;
        rig
    }

    #[tokio::test]
    async fn an_op_with_a_call_on_another_shard_than_the_home_shard_is_in_use() {
        let rig = a_contract_with_a_call_on_another_shard().await;

        let refused = rig
            .router
            .delete_contract(&orders(), seq(1), &the_ops())
            .await
            .unwrap();

        assert_eq!(refused, ContractDeletion::InUse { ops: the_ops() });
    }

    #[tokio::test]
    async fn a_contract_that_was_deleted_is_answered_unchanged_whatever_its_ops_use_on_other_shards()
     {
        let rig = rig(4);
        rig.router.put_revision(pushed(), seq(0)).await.unwrap();
        rig.router
            .delete_contract(&orders(), seq(1), &BTreeSet::new())
            .await
            .unwrap();
        rig.admit_in(2).await;

        let answer = rig
            .router
            .delete_contract(&orders(), seq(2), &the_ops())
            .await
            .unwrap();

        assert_eq!(
            answer,
            ContractDeletion::Decided(PutRevision::Unchanged {
                revision: RevisionNumber::try_from(1).unwrap()
            })
        );
    }

    #[tokio::test]
    async fn a_stale_sequence_is_answered_as_a_mismatch_whatever_the_use_of_the_ops_on_other_shards()
     {
        let rig = a_contract_with_a_call_on_another_shard().await;

        let answer = rig
            .router
            .delete_contract(&orders(), seq(0), &the_ops())
            .await
            .unwrap();

        assert_eq!(
            answer,
            ContractDeletion::Decided(PutRevision::SeqMismatch { current: seq(1) })
        );
    }

    #[tokio::test]
    async fn an_unknown_contract_is_invalid_whatever_the_use_of_the_ops_on_other_shards() {
        let rig = rig(4);
        rig.admit_in(2).await;

        let answer = rig
            .router
            .delete_contract(&orders(), seq(0), &the_ops())
            .await;

        assert!(
            matches!(answer, Err(BackendError::Invalid { .. })),
            "{answer:?}"
        );
    }
}

mod merged_answers {
    use super::*;

    #[tokio::test]
    async fn the_attempts_that_run_on_every_shard_are_counted_in_the_group_of_the_members() {
        let rig = rig(4);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        rig.queue_in(1).await;
        rig.queue_in(3).await;
        for claim in ["claim-a", "claim-b"] {
            let claimed = rig
                .router
                .claim_invocations(claim_request(&registration, claim, 1))
                .await
                .unwrap();
            assert_eq!(claimed.invocations.len(), 1);
        }

        let members = rig
            .router
            .members(&create(), &registration.node_id)
            .await
            .unwrap();

        assert_eq!(members.len(), 1);
        assert_eq!(members[0].running_attempts, 2);
    }

    #[tokio::test]
    async fn a_renewal_is_gone_when_one_shard_has_lost_the_registration() {
        let rig = rig(4);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        rig.shard(2).deregister(&registration.reg_id).await.unwrap();

        let renewed = rig
            .router
            .renew(
                &registration.session_id,
                &[RegRenewal {
                    reg_id: registration.reg_id,
                    advertised_credits: 1,
                }],
            )
            .await
            .unwrap();

        assert_eq!(renewed, vec![LeaseState::Gone]);
    }
}

mod continuation_and_sweep {
    use ostrel_backend::CLAIM_PASS_BOUND;
    use ostrel_backend::types::{DispatchSpec, SweepKind, Target};

    use super::*;
    use crate::state::test_support::{dispatch_to, group};

    /// Queues a call of `shard` in the unassigned queue of its op that only the group `elsewhere` may claim.
    async fn queue_junk_in(rig: &Rig, shard: u16) {
        let call = rig.call_in(shard);
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        let spec = DispatchSpec {
            target: Target::Unassigned {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                allowed_groups: Some(vec![group("elsewhere")]),
            },
            ..dispatch_to("workers", ts(QUEUE_EXPIRES_AT))
        };
        let moved = rig.router.dispatch(&id, spec).await.unwrap();
        assert!(matches!(moved, Transition::Applied(_)));
    }

    /// Queues a call of `shard` in the unassigned queue of its op that any group may claim.
    async fn queue_takeable_in(rig: &Rig, shard: u16) -> CallId {
        let call = rig.call_in(shard);
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        let spec = DispatchSpec {
            target: Target::Unassigned {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                allowed_groups: None,
            },
            ..dispatch_to("workers", ts(QUEUE_EXPIRES_AT))
        };
        let moved = rig.router.dispatch(&id, spec).await.unwrap();
        assert!(matches!(moved, Transition::Applied(_)));
        id
    }

    #[tokio::test]
    async fn a_claim_that_goes_on_from_a_continuation_drops_it_when_it_passes_on_to_the_next_shard()
    {
        let rig = rig(4);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        let bound = usize::try_from(CLAIM_PASS_BOUND).unwrap();
        for _ in 0..=bound {
            queue_junk_in(&rig, 2).await;
        }
        for _ in 0..3 {
            queue_junk_in(&rig, 3).await;
        }
        let takeable = queue_takeable_in(&rig, 3).await;

        let stopped = rig
            .router
            .claim_invocations(claim_request(&registration, "claim-a", 5))
            .await
            .unwrap();
        let mut carrying = claim_request(&registration, "claim-b", 5);
        carrying.continuation = stopped.continuation.clone();
        let passed_on = rig.router.claim_invocations(carrying).await.unwrap();
        let after = rig
            .router
            .claim_invocations(claim_request(&registration, "claim-c", 5))
            .await
            .unwrap();

        assert_eq!(calls_of(&stopped), Vec::<CallId>::new());
        assert!(stopped.continuation.is_some());
        assert_eq!(calls_of(&passed_on), vec![takeable]);
        assert_eq!(passed_on.continuation, None);
        assert_eq!(calls_of(&after), Vec::<CallId>::new());
    }

    #[tokio::test]
    async fn a_claim_that_goes_on_from_a_continuation_takes_from_the_shard_that_stopped_before_any_other()
     {
        let rig = rig(4);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        let bound = usize::try_from(CLAIM_PASS_BOUND).unwrap();
        for _ in 0..=bound {
            queue_junk_in(&rig, 2).await;
        }
        let on_stopped = queue_takeable_in(&rig, 2).await;
        queue_takeable_in(&rig, 3).await;

        let stopped = rig
            .router
            .claim_invocations(claim_request(&registration, "claim-a", 5))
            .await
            .unwrap();
        let mut carrying = claim_request(&registration, "claim-b", 5);
        carrying.continuation = stopped.continuation.clone();
        let continued = rig.router.claim_invocations(carrying).await.unwrap();

        assert_eq!(calls_of(&stopped), Vec::<CallId>::new());
        assert_eq!(calls_of(&continued), vec![on_stopped]);
    }

    fn invalid_detail(error: BackendError) -> String {
        let BackendError::Invalid { detail } = error else {
            panic!("expected a refusal as invalid, got {error:?}");
        };
        detail
    }

    fn tagged_with(continuation: Option<&ClaimContinuation>) -> Option<String> {
        let (shard, _inner) = continuation?.as_str().split_once(':')?;
        Some(shard.to_owned())
    }

    #[tokio::test]
    async fn a_claim_that_stops_hands_out_a_continuation_tagged_with_the_shard_it_stopped_on() {
        let rig = rig(4);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        let bound = usize::try_from(CLAIM_PASS_BOUND).unwrap();
        for _ in 0..=bound {
            queue_junk_in(&rig, 2).await;
        }

        let stopped = rig
            .router
            .claim_invocations(claim_request(&registration, "claim-a", 5))
            .await
            .unwrap();

        assert_eq!(
            tagged_with(stopped.continuation.as_ref()),
            Some("2".to_owned())
        );
    }

    #[tokio::test]
    async fn claims_that_carry_each_continuation_on_reach_an_invocation_behind_many_times_the_bound()
     {
        let rig = rig(4);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        let bound = usize::try_from(CLAIM_PASS_BOUND).unwrap();
        for _ in 0..(2 * bound + bound / 3) {
            queue_junk_in(&rig, 2).await;
        }
        let takeable = queue_takeable_in(&rig, 2).await;

        let mut answers = Vec::new();
        let mut continuation = None;
        for number in 0..3 {
            let mut request = claim_request(&registration, &format!("claim-{number}"), 5);
            request.continuation = continuation.take();
            let claimed = rig.router.claim_invocations(request).await.unwrap();
            continuation = claimed.continuation.clone();
            answers.push((
                calls_of(&claimed),
                tagged_with(claimed.continuation.as_ref()),
            ));
        }

        assert_eq!(
            answers,
            vec![
                (Vec::<CallId>::new(), Some("2".to_owned())),
                (Vec::<CallId>::new(), Some("2".to_owned())),
                (vec![takeable], None),
            ]
        );
    }

    #[tokio::test]
    async fn a_claim_sent_again_gets_the_same_answer_with_the_same_tagged_continuation_and_takes_nothing_more()
     {
        let rig = rig(4);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        let bound = usize::try_from(CLAIM_PASS_BOUND).unwrap();
        for _ in 0..=bound {
            queue_junk_in(&rig, 2).await;
        }
        let takeable = queue_takeable_in(&rig, 2).await;
        let first = claim_request(&registration, "claim-a", 5);
        let stopped = rig.router.claim_invocations(first.clone()).await.unwrap();
        let mut second = claim_request(&registration, "claim-b", 5);
        second.continuation = stopped.continuation.clone();

        let stopped_again = rig.router.claim_invocations(first).await.unwrap();
        let continued = rig.router.claim_invocations(second.clone()).await.unwrap();
        let continued_again = rig.router.claim_invocations(second).await.unwrap();

        assert_eq!(stopped_again, stopped);
        assert_eq!(calls_of(&continued), vec![takeable]);
        assert_eq!(continued_again, continued);
    }

    #[tokio::test]
    async fn a_claim_that_carries_a_continuation_no_shard_tagged_is_refused() {
        let rig = rig(4);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        let mut request = claim_request(&registration, "claim-a", 5);
        request.continuation = Some(ClaimContinuation::try_from("no-shard-in-front").unwrap());

        let refused = rig.router.claim_invocations(request).await.unwrap_err();

        assert_eq!(
            invalid_detail(refused),
            "the claim continuation is not one a claim gave"
        );
    }

    #[tokio::test]
    async fn a_claim_that_carries_a_continuation_tagged_with_a_shard_there_is_not_is_refused() {
        let rig = rig(4);
        let registration = workers();
        rig.router.register(registration.clone()).await.unwrap();
        let mut request = claim_request(&registration, "claim-a", 5);
        request.continuation = Some(ClaimContinuation::try_from("9:inner").unwrap());

        let refused = rig.router.claim_invocations(request).await.unwrap_err();

        assert_eq!(
            invalid_detail(refused),
            "the claim continuation names a shard there is not: backend internal error"
        );
    }

    async fn expired_on(rig: &Rig, shard: u16, session: &str, number: u64) {
        let registration = Registration {
            reg_id: pinned_reg_id(number),
            ..registration(session, "workers", &[create()])
        };
        rig.shard(shard).register(registration).await.unwrap();
    }

    /// How many registrations each shard has deleted since the last call: one membership change for each, as every
    /// registration of these tests serves one op.
    fn deleted_on_each(events: &mut [EventStream]) -> Vec<usize> {
        events.iter_mut().map(|shard| drain(shard).len()).collect()
    }

    #[tokio::test]
    async fn a_registrations_sweep_deletes_no_more_than_its_budget_and_counts_the_most_one_shard_deleted()
     {
        let rig = rig(4);
        let held = [3_u64, 3, 1, 2];
        let mut number = 1;
        for (shard, how_many) in held.iter().enumerate() {
            for _ in 0..*how_many {
                expired_on(
                    &rig,
                    u16::try_from(shard).unwrap(),
                    &format!("s{number}"),
                    number,
                )
                .await;
                number += 1;
            }
        }
        rig.clock.advance(Duration::from_secs(1)).unwrap();
        let mut events = Vec::new();
        for shard in 0..4 {
            events.push(
                rig.shard(shard)
                    .subscribe(&[Channel::Membership])
                    .await
                    .unwrap(),
            );
        }

        let first = rig.router.sweep(SweepKind::Registrations, 4).await.unwrap();
        let after_first = deleted_on_each(&mut events);
        let second = rig.router.sweep(SweepKind::Registrations, 4).await.unwrap();
        let after_second = deleted_on_each(&mut events);
        let third = rig.router.sweep(SweepKind::Registrations, 4).await.unwrap();
        let after_third = deleted_on_each(&mut events);

        assert_eq!((first, after_first), (3, vec![3, 1, 0, 0]));
        assert_eq!((second, after_second), (2, vec![0, 2, 1, 1]));
        assert_eq!((third, after_third), (1, vec![0, 0, 0, 1]));
    }
}

#[tokio::test]
async fn members_are_answered_from_the_shards_that_answer_while_a_shard_other_than_the_home_is_down()
 {
    let rig = crate::sharded_races_test::gated();
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let away = rig
        .map
        .shards()
        .find(|shard| *shard != rig.map.home_shard())
        .unwrap();
    crate::sharded_replay_test::down(&rig, away.get());

    let members = rig
        .router
        .members(&create(), &registration.node_id)
        .await
        .unwrap();

    assert_eq!(members.len(), 1);
    assert_eq!(members[0].live_registrations, 1);
}

#[tokio::test]
async fn members_are_refused_while_the_home_shard_is_down() {
    let rig = crate::sharded_races_test::gated();
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    crate::sharded_replay_test::down(&rig, rig.map.home_shard().get());

    let members = rig.router.members(&create(), &registration.node_id).await;

    assert!(
        matches!(&members, Err(error) if error.is_retryable()),
        "{members:?}"
    );
}
