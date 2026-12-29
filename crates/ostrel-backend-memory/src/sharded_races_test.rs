//! The windows between the steps of an admission that spans shards, each held open at the step that follows it
//! while a competing request or the sweep lands in it.

use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::conformance::{Faults, FaultyBackend};
use ostrel_backend::types::{
    Admission, CallSelector, CancelRequest, Made, QuotaCheck, QuotaTerms, SweepKind,
};
use ostrel_backend::{
    Backend, BackendError, Clock, ManualClock, RESERVATION_LEASE, ShardCount, ShardIndex,
    ShardableBackend, ShardedBackend, SlotMap,
};
use ostrel_gateway_proto::identifiers::{CallId, Slot};
use tokio::task::JoinHandle;

use crate::MemoryBackend;
use crate::state::test_support::{create, idempotent_call, new_call, rate_check, slots_check, ts};

pub(crate) type Shard = FaultyBackend<MemoryBackend>;

pub(crate) struct Gated {
    pub(crate) router: ShardedBackend<Shard>,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) map: SlotMap,
}

/// A clock that moves forward by a fixed step every time it is read, so that a shard on it ages between two
/// steps of one claim without a test moving it.
struct SteppingClock {
    now: ManualClock,
    step: Duration,
}

impl Clock for SteppingClock {
    fn now(&self) -> ostrel_values::Ts {
        self.now.advance(self.step).unwrap();
        self.now.now()
    }

    fn sleep_until(&self, until: ostrel_values::Ts) -> ostrel_backend::Sleep<'_> {
        self.now.sleep_until(until)
    }
}

pub(crate) fn gated() -> Arc<Gated> {
    gated_with(None)
}

/// The rig with the clock of one shard stepping by `step` at every read.
fn gated_stepping(shard: u16, step: Duration) -> Arc<Gated> {
    gated_with(Some((shard, step)))
}

fn gated_with(stepping: Option<(u16, Duration)>) -> Arc<Gated> {
    let clock = Arc::new(ManualClock::new(ts(1_000)));
    let map = SlotMap::new(ShardCount::new(4).unwrap());
    let shards = (0..4)
        .map(|index| match stepping {
            Some((shard, step)) if shard == index => {
                FaultyBackend::new(MemoryBackend::new(Arc::new(SteppingClock {
                    now: ManualClock::new(ts(1_000)),
                    step,
                })))
            }
            _ => FaultyBackend::new(MemoryBackend::new(Arc::<ManualClock>::clone(&clock))),
        })
        .collect();
    Arc::new(Gated {
        router: ShardedBackend::new(map, shards).unwrap(),
        clock,
        map,
    })
}

impl Gated {
    pub(crate) fn shard(&self, index: u16) -> &Shard {
        self.router.shard(ShardIndex::new(index)).unwrap()
    }

    fn faults(&self, index: u16) -> &Faults {
        self.shard(index).faults()
    }

    pub(crate) fn call_in(
        &self,
        shard: u16,
        quotas: Vec<QuotaCheck>,
    ) -> ostrel_backend::types::NewCall {
        let first = self.map.slots_of(ShardIndex::new(shard)).unwrap().start;
        let mut call = new_call(&create(), ts(1_000_000));
        call.call_id = call.call_id.with_slot(Slot::new(first).unwrap());
        call.record.call_id = call.call_id.to_string();
        call.quotas = quotas;
        call
    }

    /// The shard that enforces `quota` and `how_many` shards that do not, in the order of their index.
    fn apart_from(&self, quota: &QuotaCheck, how_many: usize) -> (u16, Vec<u16>) {
        let terms = QuotaTerms::of(quota).unwrap();
        let enforcing = self.router.shard_of_quota(&terms.key_hash()).get();
        let others = (0..4)
            .filter(|shard| *shard != enforcing)
            .take(how_many)
            .collect();
        (enforcing, others)
    }

    async fn end(&self, call: CallId) {
        self.router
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
}

fn admitting(
    rig: &Arc<Gated>,
    call: ostrel_backend::types::NewCall,
) -> JoinHandle<ostrel_backend::Result<Admission>> {
    let rig = Arc::clone(rig);
    tokio::spawn(async move { rig.router.admit(call).await })
}

fn the_slot() -> QuotaCheck {
    slots_check("per-client", "client-a", 1)
}

fn throttled(quota: &str) -> Admission {
    Admission::Throttled {
        quota: quota.to_owned(),
        retry_after: Duration::ZERO,
    }
}

fn is_admitted(admission: &Admission) -> bool {
    matches!(admission, Admission::Admitted { .. })
}

#[tokio::test]
async fn the_sweep_leaves_the_place_of_a_call_whose_admission_is_still_on_its_way() {
    let rig = gated();
    let (_, shards) = rig.apart_from(&the_slot(), 2);
    let on_its_way = rig.faults(shards[0]).hold_admissions();
    let call = rig.call_in(shards[0], vec![the_slot()]);
    let call_id = call.call_id;
    let first = admitting(&rig, call);
    on_its_way.until_calls(1).await;

    let swept = rig.router.sweep(SweepKind::Quotas, 10).await.unwrap();
    let rival = rig
        .router
        .admit(rig.call_in(shards[1], vec![the_slot()]))
        .await;
    on_its_way.release();
    let admitted = first.await.unwrap().unwrap();

    assert_eq!(swept, 0, "a place whose lease has not lapsed is not swept");
    assert_eq!(rival.unwrap(), throttled("per-client"));
    assert!(is_admitted(&admitted), "{admitted:?}");
    assert_eq!(
        rig.router
            .admit(rig.call_in(shards[1], vec![the_slot()]))
            .await
            .unwrap(),
        throttled("per-client"),
        "the confirmed place is kept while the call lives"
    );
    rig.end(call_id).await;
    assert!(is_admitted(
        &rig.router
            .admit(rig.call_in(shards[1], vec![the_slot()]))
            .await
            .unwrap()
    ));
}

#[tokio::test]
async fn a_call_admitted_after_its_place_was_taken_back_is_refused_and_the_taker_keeps_the_place() {
    let rig = gated();
    let (_, shards) = rig.apart_from(&the_slot(), 2);
    let on_its_way = rig.faults(shards[0]).hold_admissions();
    let late = rig.call_in(shards[0], vec![the_slot()]);
    let late_id = late.call_id;
    let first = admitting(&rig, late);
    on_its_way.until_calls(1).await;
    rig.clock.advance(RESERVATION_LEASE).unwrap();

    let taker = rig
        .router
        .admit(rig.call_in(shards[1], vec![the_slot()]))
        .await
        .unwrap();
    on_its_way.release();
    let refused = first.await.unwrap();

    assert!(is_admitted(&taker), "{taker:?}");
    assert_eq!(rig.router.reclaimed_reservations(), 1);
    assert!(
        matches!(refused, Err(BackendError::Conflict { .. })),
        "the late admission must not run outside its quota: {refused:?}"
    );
    assert!(rig.router.call(&late_id).await.unwrap().is_none());
    assert_eq!(
        rig.router
            .admit(rig.call_in(shards[0], vec![the_slot()]))
            .await
            .unwrap(),
        throttled("per-client"),
        "the refused request left the place of the taker alone"
    );
}

#[tokio::test]
async fn a_request_that_fails_after_taking_a_place_a_twin_request_also_holds_leaves_the_place_to_the_twin()
 {
    let rig = gated();
    let (_, shards) = rig.apart_from(&the_slot(), 2);
    let on_its_way = rig.faults(shards[0]).hold_admissions();
    let call = rig.call_in(shards[0], vec![the_slot()]);
    let first = admitting(&rig, call.clone());
    on_its_way.until_calls(1).await;
    let passing = rig.faults(shards[0]).hold_admissions();
    passing.release();
    rig.faults(shards[0]).fail_admissions(1);

    let twin = rig.router.admit(call).await;
    let rival = rig
        .router
        .admit(rig.call_in(shards[1], vec![the_slot()]))
        .await;
    on_its_way.release();
    let admitted = first.await.unwrap().unwrap();

    assert!(
        matches!(twin, Err(BackendError::NotExecuted { .. })),
        "{twin:?}"
    );
    assert_eq!(
        rival.unwrap(),
        throttled("per-client"),
        "the twin that gave up its claim did not free the place the first request holds"
    );
    assert!(is_admitted(&admitted), "{admitted:?}");
}

#[tokio::test]
async fn a_request_that_fails_after_taking_the_token_a_twin_request_took_does_not_refund_it() {
    let rig = gated();
    let rate = rate_check("per-tenant", "acme", 1.0, 1);
    let (_, shards) = rig.apart_from(&rate, 2);
    let on_its_way = rig.faults(shards[0]).hold_admissions();
    let call = rig.call_in(shards[0], vec![rate.clone()]);
    let first = admitting(&rig, call.clone());
    on_its_way.until_calls(1).await;
    let passing = rig.faults(shards[0]).hold_admissions();
    passing.release();
    rig.faults(shards[0]).fail_admissions(1);

    let twin = rig.router.admit(call).await;
    let rival = rig.router.admit(rig.call_in(shards[1], vec![rate])).await;
    on_its_way.release();
    first.await.unwrap().unwrap();

    assert!(
        matches!(twin, Err(BackendError::NotExecuted { .. })),
        "{twin:?}"
    );
    assert_eq!(
        rival.unwrap(),
        Admission::Throttled {
            quota: "per-tenant".to_owned(),
            retry_after: Duration::from_secs(1),
        },
        "the one token was consumed by the first request, and the twin's failure refunded nothing"
    );
}

#[tokio::test]
async fn a_failed_admission_gives_its_place_back_at_once() {
    let rig = gated();
    let (_, shards) = rig.apart_from(&the_slot(), 2);
    rig.faults(shards[0]).fail_admissions(1);

    let failed = rig
        .router
        .admit(rig.call_in(shards[0], vec![the_slot()]))
        .await;
    let next = rig
        .router
        .admit(rig.call_in(shards[1], vec![the_slot()]))
        .await
        .unwrap();

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert!(
        is_admitted(&next),
        "the place did not wait for its lease: {next:?}"
    );
}

#[tokio::test]
async fn an_admission_whose_place_is_gone_while_its_call_lives_fails_loudly() {
    let rig = gated();
    let (enforcing, shards) = rig.apart_from(&the_slot(), 1);
    let on_its_way = rig.faults(shards[0]).hold_admissions();
    let call = rig.call_in(shards[0], vec![the_slot()]);
    let call_id = call.call_id;
    let first = admitting(&rig, call);
    on_its_way.until_calls(1).await;
    let terms = QuotaTerms::of(&the_slot()).unwrap();
    assert!(
        rig.shard(enforcing)
            .free_place(terms.key_hash(), &call_id)
            .await
            .unwrap()
    );
    on_its_way.release();

    let answer = first.await.unwrap();

    let Err(BackendError::Internal { source }) = answer else {
        panic!("the call runs outside its quota and must be reported: {answer:?}");
    };
    assert_eq!(
        source.to_string(),
        format!("the place of call {call_id} under quota per-client is gone while the call lives")
    );
}

#[tokio::test]
async fn a_confirmed_rate_place_makes_a_resent_reservation_attach_and_consume_nothing_more() {
    let rig = gated();
    let rate = rate_check("per-tenant", "acme", 1.0, 1);
    let terms = QuotaTerms::of(&rate).unwrap();
    let (enforcing, shards) = rig.apart_from(&rate, 1);
    let holder = rig.call_in(shards[0], Vec::new()).call_id;
    let reservation = ostrel_backend::types::QuotaReservation {
        terms: terms.clone(),
        holder,
        request: ostrel_backend::types::ReservationRequestId::new("test", 0),
        lease: RESERVATION_LEASE,
    };
    let shard = rig.shard(enforcing);
    assert_eq!(
        shard.reserve_quota(reservation.clone()).await.unwrap(),
        ostrel_backend::types::Reserved::Taken
    );
    shard
        .confirm_quota(terms.key_hash(), &holder)
        .await
        .unwrap();

    let resent = shard.reserve_quota(reservation).await.unwrap();

    assert_eq!(
        resent,
        ostrel_backend::types::Reserved::Taken,
        "the one token was consumed once and the resent reservation attaches to it"
    );
}

#[tokio::test]
async fn a_refused_reservation_asks_the_shards_of_at_most_eight_confirmed_places() {
    let rig = gated();
    let full = slots_check("per-client", "client-a", 10);
    let (_, shards) = rig.apart_from(&full, 3);
    for _ in 0..10 {
        let admitted = rig
            .router
            .admit(rig.call_in(shards[0], vec![full.clone()]))
            .await
            .unwrap();
        assert!(is_admitted(&admitted));
    }
    let asked = rig.faults(shards[0]).hold_calls();
    asked.release();

    let refused = rig
        .router
        .admit(rig.call_in(shards[1], vec![full]))
        .await
        .unwrap();

    assert_eq!(refused, throttled("per-client"));
    assert_eq!(
        asked.calls(),
        8,
        "of ten confirmed places only the oldest eight are asked about"
    );
}

#[tokio::test]
async fn the_sweep_of_confirmed_places_resumes_where_the_last_pass_stopped() {
    let rig = gated();
    let full = slots_check("per-client", "client-a", 4);
    let (enforcing, shards) = rig.apart_from(&full, 1);
    let mut holders = Vec::new();
    for _ in 0..4 {
        let call = rig.call_in(shards[0], vec![full.clone()]);
        holders.push(call.call_id);
        assert!(is_admitted(&rig.router.admit(call).await.unwrap()));
    }
    let terms = QuotaTerms::of(&full).unwrap();
    let listed = rig.shard(enforcing).slot_holds(None, 10).await.unwrap();
    let later: Vec<CallId> = listed.iter().skip(2).map(|hold| hold.holder).collect();
    assert_eq!(listed.len(), 4);
    assert!(listed.iter().all(|hold| hold.key_hash == terms.key_hash()));
    for holder in &later {
        rig.end(*holder).await;
    }

    let first = rig.router.sweep(SweepKind::Quotas, 2).await.unwrap();
    let second = rig.router.sweep(SweepKind::Quotas, 2).await.unwrap();

    assert_eq!(first, 0, "the two oldest places belong to calls that live");
    assert_eq!(
        second, 2,
        "the next pass starts after the places the first one looked at"
    );
}

pub(crate) fn keyed(request: u8, quotas: Vec<QuotaCheck>) -> ostrel_backend::types::NewCall {
    let mut call = idempotent_call(&create(), ts(1_000_000), request);
    call.call_id = call.call_id.with_slot(call.dedup.as_ref().unwrap().slot());
    call.record.call_id = call.call_id.to_string();
    call.quotas = quotas;
    call
}

#[tokio::test]
async fn a_call_that_was_to_attach_to_the_holder_of_its_key_takes_a_slot_when_the_holder_ends_meanwhile()
 {
    let rig = gated();
    let key_shard = rig.map.shard_of(keyed(7, Vec::new()).call_id.slot()).get();
    let slot = (0..1_000_u32)
        .map(|n| slots_check("per-client", &format!("client-{n}"), 1))
        .find(|slot| rig.apart_from(slot, 1).0 != key_shard)
        .unwrap();
    let (enforcing, _) = rig.apart_from(&slot, 0);
    let rival_shard = (0..4)
        .find(|shard| *shard != key_shard && *shard != enforcing)
        .unwrap();
    let first = keyed(7, vec![slot.clone()]);
    let holder_id = first.call_id;
    assert!(is_admitted(&rig.router.admit(first).await.unwrap()));
    let on_its_way = rig.faults(key_shard).hold_admissions();
    let second = keyed(7, vec![slot.clone()]);
    let second_id = second.call_id;
    let attaching = admitting(&rig, second);
    on_its_way.until_calls(1).await;
    rig.end(holder_id).await;
    on_its_way.release();

    let answer = attaching.await.unwrap().unwrap();

    let rival = rig
        .router
        .admit(rig.call_in(rival_shard, vec![slot.clone()]))
        .await
        .unwrap();
    assert!(
        matches!(&answer, Admission::Admitted { call_id, made: Made::New, .. } if *call_id == second_id),
        "{answer:?}"
    );
    assert_eq!(
        rival,
        throttled("per-client"),
        "the call that took the key over holds the slot"
    );
    rig.end(second_id).await;
    assert!(is_admitted(
        &rig.router
            .admit(rig.call_in(rival_shard, vec![slot]))
            .await
            .unwrap()
    ));
}

#[tokio::test]
async fn an_admission_whose_second_quota_cannot_be_reached_gives_back_the_place_it_took_under_the_first()
 {
    let rig = gated();
    let first = (0..1_000_u32)
        .map(|n| slots_check("per-client", &format!("first-{n}"), 1))
        .next()
        .unwrap();
    let (enforcing_first, _) = rig.apart_from(&first, 0);
    let second = (0..1_000_u32)
        .map(|n| slots_check("per-region", &format!("second-{n}"), 1))
        .find(|check| rig.apart_from(check, 0).0 != enforcing_first)
        .unwrap();
    let (enforcing_second, _) = rig.apart_from(&second, 0);
    let owner = (0..4)
        .find(|shard| *shard != enforcing_first && *shard != enforcing_second)
        .unwrap();
    rig.faults(enforcing_second).make_unavailable(1);

    let failed = rig
        .router
        .admit(rig.call_in(owner, vec![first.clone(), second]))
        .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    let rival = rig
        .router
        .admit(rig.call_in(owner, vec![first]))
        .await
        .unwrap();
    assert!(
        is_admitted(&rival),
        "the place taken under the first quota was given back at once, not left to lapse: {rival:?}"
    );
}

#[tokio::test]
async fn a_shard_that_is_down_does_not_stop_the_sweep_of_the_holds_the_other_shards_keep() {
    let rig = gated();
    let low = slots_check("per-client", "client-a", 1);
    let (low_shard, _) = rig.apart_from(&low, 0);
    let high = (0..1_000_u32)
        .map(|n| slots_check("per-region", &format!("region-{n}"), 1))
        .find(|check| rig.apart_from(check, 0).0 > low_shard)
        .unwrap();
    let (high_shard, _) = rig.apart_from(&high, 0);
    let (low_shard, high_shard) = if low_shard < high_shard {
        (low_shard, high_shard)
    } else {
        (high_shard, low_shard)
    };
    let owner = (0..4)
        .find(|shard| *shard != low_shard && *shard != high_shard)
        .unwrap();
    for (check, shard) in [(&low, low_shard), (&high, high_shard)] {
        let reservation = ostrel_backend::types::QuotaReservation {
            terms: QuotaTerms::of(check).unwrap(),
            holder: rig.call_in(owner, Vec::new()).call_id,
            request: ostrel_backend::types::ReservationRequestId::new("test", 0),
            lease: RESERVATION_LEASE,
        };
        rig.shard(shard).reserve_quota(reservation).await.unwrap();
    }
    rig.clock.advance(RESERVATION_LEASE).unwrap();
    rig.faults(low_shard).make_unavailable(2);

    let swept = rig.router.sweep(SweepKind::Quotas, 10).await.unwrap();
    let later = rig.router.sweep(SweepKind::Quotas, 10).await.unwrap();

    assert_eq!(swept, 1, "the shard that is up gave its lapsed place back");
    assert_eq!(
        later, 1,
        "the shard that was down gives its place back when it is up"
    );
}

mod group_lock {
    use ostrel_backend::types::{ClaimId, DispatchedClaim, NotClaimed, Registration};

    use super::*;
    use crate::sharded_test::{calls_of, is_claimed, local_claim, workers};
    use crate::state::test_support::{claim_request, dispatch_to, with_group_limit};

    fn limited_in(rig: &Gated, shard: u16) -> ostrel_backend::types::NewCall {
        let mut call = with_group_limit(rig.call_in(shard, Vec::new()), 1);
        call.timeout = Duration::from_secs(3_600);
        call
    }

    async fn combined(
        rig: &Gated,
        call: ostrel_backend::types::NewCall,
        registration: &Registration,
        claim_id: &str,
    ) -> DispatchedClaim {
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        rig.router
            .dispatch_and_claim(
                &id,
                dispatch_to("workers", ts(10_000_000_000)),
                local_claim(registration, claim_id),
            )
            .await
            .unwrap()
    }

    fn long_lived() -> Registration {
        Registration {
            lease_ttl: Duration::from_secs(3_600),
            ..workers()
        }
    }

    async fn rival_can_lock(rig: &Gated, registration: &Registration) -> bool {
        let enforcing = rig
            .router
            .shard(
                rig.router
                    .shard_of_group_limit(&create(), &registration.group),
            )
            .unwrap();
        enforcing
            .lock_group(
                &create(),
                &registration.group,
                &ClaimId::try_from("rival").unwrap(),
                RESERVATION_LEASE,
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn the_lock_of_a_step_whose_answer_was_lost_is_kept_until_it_lapses() {
        let rig = gated();
        let registration = long_lived();
        rig.router.register(registration.clone()).await.unwrap();
        let call = limited_in(&rig, 0);
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        rig.faults(0).lose_limited_step_answers(1);

        let lost = rig
            .router
            .dispatch_and_claim(
                &id,
                dispatch_to("workers", ts(10_000_000_000)),
                local_claim(&registration, "claim-lost"),
            )
            .await;

        assert!(
            matches!(lost, Err(BackendError::Ambiguous { .. })),
            "{lost:?}"
        );
        assert!(
            !rival_can_lock(&rig, &registration).await,
            "the step may yet apply, so a rival may not count attempts until the lock lapses"
        );
        rig.clock.advance(RESERVATION_LEASE).unwrap();
        assert!(rival_can_lock(&rig, &registration).await);
    }

    #[tokio::test]
    async fn the_lock_of_a_claim_whose_answer_was_lost_is_kept_until_it_lapses() {
        let rig = gated();
        let registration = long_lived();
        rig.router.register(registration.clone()).await.unwrap();
        let call = limited_in(&rig, 0);
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        rig.router
            .dispatch(&id, dispatch_to("workers", ts(10_000_000_000)))
            .await
            .unwrap();
        rig.faults(0).lose_limited_step_answers(1);

        let lost = rig
            .router
            .claim_invocations(claim_request(&registration, "claim-lost", 5))
            .await;

        assert!(
            matches!(lost, Err(BackendError::Ambiguous { .. })),
            "{lost:?}"
        );
        assert!(!rival_can_lock(&rig, &registration).await);
        rig.clock.advance(RESERVATION_LEASE).unwrap();
        assert!(rival_can_lock(&rig, &registration).await);
    }

    #[tokio::test]
    async fn a_resend_of_a_claim_whose_step_is_still_on_its_way_neither_takes_nor_frees_its_lock() {
        let rig = gated();
        let registration = long_lived();
        rig.router.register(registration.clone()).await.unwrap();
        let call = limited_in(&rig, 0);
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        let on_its_way = rig.faults(0).hold_limited_steps();
        let send = |rig: Arc<Gated>, registration: Registration| async move {
            rig.router
                .dispatch_and_claim(
                    &id,
                    dispatch_to("workers", ts(10_000_000_000)),
                    local_claim(&registration, "claim-a"),
                )
                .await
        };
        let first = tokio::spawn(send(Arc::clone(&rig), registration.clone()));
        on_its_way.until_calls(1).await;
        rig.faults(0).hold_limited_steps().release();

        let resent = send(Arc::clone(&rig), registration.clone()).await.unwrap();
        let rival_locks = rival_can_lock(&rig, &registration).await;
        on_its_way.release();
        let first = first.await.unwrap().unwrap();

        assert!(
            !is_claimed(&resent),
            "the lock belongs to the send whose step is on its way: {resent:?}"
        );
        assert!(
            !rival_locks,
            "the resend did not free the lock of the send that is still on its way"
        );
        assert!(
            matches!(
                first,
                DispatchedClaim::Dispatched {
                    transition: ostrel_backend::types::Transition::Stale,
                    because: NotClaimed::CallNotAdmitted,
                }
            ),
            "the resend already dispatched the call, so the late step is stale: {first:?}"
        );
    }

    #[tokio::test]
    async fn a_claim_sent_again_while_its_first_send_is_on_its_way_to_a_later_shard_waits_for_it_and_is_answered_what_it_took()
     {
        let rig = gated();
        let registration = long_lived();
        rig.router.register(registration.clone()).await.unwrap();
        let queue_limited = async |shard: u16| {
            let call = limited_in(&rig, shard);
            let id = call.call_id;
            rig.router.admit(call).await.unwrap();
            rig.router
                .dispatch(&id, dispatch_to("workers", ts(10_000_000_000)))
                .await
                .unwrap();
            id
        };
        let on_second = queue_limited(1).await;
        let on_its_way = rig.faults(1).hold_limited_steps();
        let request = claim_request(&registration, "claim-b", 5);
        let first = tokio::spawn({
            let rig = Arc::clone(&rig);
            let request = request.clone();
            async move { rig.router.claim_invocations(request).await }
        });
        on_its_way.until_calls(1).await;
        rig.faults(1).hold_limited_steps().release();
        let on_first = queue_limited(0).await;

        let resent = tokio::spawn({
            let rig = Arc::clone(&rig);
            let request = request.clone();
            async move { rig.router.claim_invocations(request).await }
        });
        let claim_id = ClaimId::try_from("claim-b").unwrap();
        tokio::time::timeout(Duration::from_secs(60), async {
            while rig.router.sends_on_their_way(&claim_id) < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the resend is waiting for the first send");
        assert!(!resent.is_finished(), "the resend waits for the first send");
        on_its_way.release();
        let first = first.await.unwrap().unwrap();
        let resent = resent.await.unwrap().unwrap();
        let again = rig.router.claim_invocations(request).await.unwrap();
        let holders = {
            let mut holders = Vec::new();
            for shard in 0..4 {
                let held = rig
                    .shard(shard)
                    .replay_claim(&claim_request(&registration, "claim-b", 5))
                    .await
                    .unwrap();
                if held.is_some_and(|held| !held.invocations.is_empty()) {
                    holders.push(shard);
                }
            }
            holders
        };

        assert_eq!(calls_of(&first), vec![on_second]);
        assert_eq!(
            resent, first,
            "the resend waited for the first send and was given its answer"
        );
        assert_eq!(again, first, "the replay answers the first send");
        assert_eq!(holders, vec![1], "one shard holds the entries of the id");
        assert_ne!(on_first, on_second);
    }

    #[tokio::test]
    async fn a_claim_on_a_shard_that_ages_past_every_room_it_is_given_claims_nothing_and_gives_back_the_credit()
     {
        let registration = long_lived();
        let keeper = gated().router.shard_of_credits(&registration.reg_id).get();
        let owner = (0..4).find(|shard| *shard != keeper).unwrap();
        let rig = gated_stepping(owner, Duration::from_secs(20));
        rig.router.register(registration.clone()).await.unwrap();
        let free = async |rig: &Gated| {
            rig.shard(keeper)
                .free_credits(&[registration.reg_id])
                .await
                .unwrap()[0]
        };
        let before = free(&rig).await;

        let answer = combined(&rig, limited_in(&rig, owner), &registration, "claim-aging").await;

        assert!(
            matches!(
                answer,
                DispatchedClaim::Dispatched {
                    because: NotClaimed::GroupAtLimit,
                    ..
                }
            ),
            "{answer:?}"
        );
        assert_eq!(free(&rig).await, before, "the credit it took is given back");
    }

    #[tokio::test]
    async fn a_claim_that_meets_the_lock_of_another_claim_takes_nothing_and_the_limit_holds() {
        let rig = gated();
        let registration = long_lived();
        rig.router.register(registration.clone()).await.unwrap();
        let counting = rig.faults(3).hold_group_counts();
        let slow = {
            let rig = Arc::clone(&rig);
            let registration = registration.clone();
            tokio::spawn(async move {
                combined(&rig, limited_in(&rig, 0), &registration, "claim-slow").await
            })
        };
        counting.until_calls(1).await;

        let quick = combined(&rig, limited_in(&rig, 1), &registration, "claim-quick").await;
        counting.release();
        let slow = slow.await.unwrap();

        assert!(
            !is_claimed(&quick),
            "the lock is held by the claim that is counting: {quick:?}"
        );
        assert!(
            is_claimed(&slow),
            "the claim that holds the lock starts: {slow:?}"
        );
    }

    #[tokio::test]
    async fn a_claim_whose_lock_lapsed_while_it_counted_does_not_start_beside_the_claim_that_took_the_lock()
     {
        let rig = gated();
        let registration = long_lived();
        rig.router.register(registration.clone()).await.unwrap();
        let counting = rig.faults(3).hold_group_counts();
        let slow = {
            let rig = Arc::clone(&rig);
            let registration = registration.clone();
            tokio::spawn(async move {
                combined(&rig, limited_in(&rig, 0), &registration, "claim-slow").await
            })
        };
        counting.until_calls(1).await;
        rig.clock.advance(RESERVATION_LEASE).unwrap();
        let passing = rig.faults(3).hold_group_counts();
        passing.release();

        let quick = combined(&rig, limited_in(&rig, 1), &registration, "claim-quick").await;
        counting.release();
        let slow = slow.await.unwrap();

        assert!(
            is_claimed(&quick),
            "the claim that holds the lock starts: {quick:?}"
        );
        assert!(
            !is_claimed(&slow),
            "the limit of one holds though the first claim's lock lapsed while it counted"
        );
    }
}

mod credits {
    use ostrel_backend::types::{LeaseState, RegRenewal, Registration};

    use super::*;
    use crate::sharded_test::{is_claimed, local_claim, workers};
    use crate::state::test_support::{claim_request, dispatch_to};

    #[tokio::test]
    async fn a_resent_step_that_fails_does_not_give_back_the_credit_the_first_send_runs_on() {
        let rig = gated();
        let registration = Registration {
            lease_ttl: Duration::from_secs(3_600),
            ..workers()
        };
        rig.router.register(registration.clone()).await.unwrap();
        let keeper = rig.router.shard_of_credits(&registration.reg_id).get();
        let owner = (0..4).find(|shard| *shard != keeper).unwrap();
        let call = rig.call_in(owner, Vec::new());
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        let send = |claim_id: &'static str| {
            let rig = Arc::clone(&rig);
            let registration = registration.clone();
            async move {
                rig.router
                    .dispatch_and_claim(
                        &id,
                        dispatch_to("workers", ts(10_000_000_000)),
                        local_claim(&registration, claim_id),
                    )
                    .await
            }
        };
        rig.faults(owner).lose_step_answers(1);
        let first = send("claim-a").await;
        assert!(
            matches!(first, Err(BackendError::Ambiguous { .. })),
            "{first:?}"
        );
        let free = async |rig: &Gated| {
            rig.shard(keeper)
                .free_credits(&[registration.reg_id])
                .await
                .unwrap()
        };
        assert_eq!(free(&rig).await, vec![2], "the first send spent a credit");
        rig.faults(owner).make_unavailable(1);

        let resent = send("claim-a").await;

        assert!(
            matches!(resent, Err(BackendError::NotExecuted { .. })),
            "{resent:?}"
        );
        assert_eq!(
            free(&rig).await,
            vec![2],
            "the attempt of the first send runs on that credit"
        );
        let attached = send("claim-a").await.unwrap();
        assert!(is_claimed(&attached), "{attached:?}");
    }

    #[tokio::test]
    async fn a_claim_is_refused_up_front_while_the_shard_that_keeps_the_credits_is_down_and_starts_nothing()
     {
        let rig = gated();
        let registration = Registration {
            lease_ttl: Duration::from_secs(3_600),
            ..workers()
        };
        rig.router.register(registration.clone()).await.unwrap();
        let keeper = rig.router.shard_of_credits(&registration.reg_id).get();
        let owner = (0..4).find(|shard| *shard != keeper).unwrap();
        let call = rig.call_in(owner, Vec::new());
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        rig.router
            .dispatch(&id, dispatch_to("workers", ts(10_000_000_000)))
            .await
            .unwrap();
        rig.faults(keeper).make_unavailable(1_000);

        let refused = rig
            .router
            .claim_invocations(claim_request(&registration, "claim-down-keeper", 5))
            .await;

        assert!(
            matches!(refused, Err(BackendError::NotExecuted { .. })),
            "{refused:?}"
        );
        rig.faults(keeper).make_unavailable(0);
        let claimed = rig
            .router
            .claim_invocations(claim_request(&registration, "claim-up-keeper", 5))
            .await
            .unwrap();
        assert_eq!(
            claimed.invocations.len(),
            1,
            "nothing was started by the refused claim"
        );
    }

    #[tokio::test]
    async fn a_renewal_advertises_the_credits_afresh_on_the_shard_that_keeps_them() {
        let rig = gated();
        let registration = Registration {
            lease_ttl: Duration::from_secs(3_600),
            ..workers()
        };
        rig.router.register(registration.clone()).await.unwrap();
        let keeper = rig.router.shard_of_credits(&registration.reg_id).get();
        let owner = (0..4).find(|shard| *shard != keeper).unwrap();
        let call = rig.call_in(owner, Vec::new());
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        rig.router
            .dispatch(&id, dispatch_to("workers", ts(10_000_000_000)))
            .await
            .unwrap();
        let free = async |rig: &Gated| {
            rig.shard(keeper)
                .free_credits(&[registration.reg_id])
                .await
                .unwrap()[0]
        };
        let advertised = free(&rig).await;
        rig.router
            .claim_invocations(claim_request(&registration, "claim-a", 5))
            .await
            .unwrap();
        assert_eq!(free(&rig).await, advertised - 1);

        let renewed = rig
            .router
            .renew(
                &registration.session_id,
                &[RegRenewal {
                    reg_id: registration.reg_id,
                    advertised_credits: advertised,
                }],
            )
            .await
            .unwrap();

        assert!(
            matches!(renewed.as_slice(), [LeaseState::Ok { .. }]),
            "{renewed:?}"
        );
        assert_eq!(
            free(&rig).await,
            advertised,
            "the ledger starts again from what the renewal advertises"
        );
    }

    #[tokio::test]
    async fn a_claim_keeps_only_the_credits_of_the_invocations_it_took() {
        let rig = gated();
        let registration = Registration {
            lease_ttl: Duration::from_secs(3_600),
            ..workers()
        };
        rig.router.register(registration.clone()).await.unwrap();
        let keeper = rig.router.shard_of_credits(&registration.reg_id).get();
        let owner = (0..4).find(|shard| *shard != keeper).unwrap();
        let call = rig.call_in(owner, Vec::new());
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        rig.router
            .dispatch(&id, dispatch_to("workers", ts(10_000_000_000)))
            .await
            .unwrap();
        let free = async |rig: &Gated| {
            rig.shard(keeper)
                .free_credits(&[registration.reg_id])
                .await
                .unwrap()[0]
        };
        let before = free(&rig).await;

        let claimed = rig
            .router
            .claim_invocations(claim_request(&registration, "claim-a", 5))
            .await
            .unwrap();

        assert_eq!(claimed.invocations.len(), 1);
        assert_eq!(
            free(&rig).await,
            before - 1,
            "the credits it asked for and did not use are given back"
        );
    }
}

mod fan_out {
    use ostrel_backend::types::{Deregistration, LeaseState, RegRenewal, Registration};

    use super::*;
    use crate::sharded_test::workers;

    fn long_lived() -> Registration {
        Registration {
            lease_ttl: Duration::from_secs(3_600),
            ..workers()
        }
    }

    async fn is_held_by(rig: &Gated, shard: u16, registration: &Registration) -> bool {
        !rig.shard(shard)
            .members(&create(), &registration.node_id)
            .await
            .unwrap()
            .is_empty()
    }

    async fn holders(rig: &Gated, registration: &Registration) -> Vec<bool> {
        let mut held = Vec::new();
        for shard in 0..4 {
            held.push(is_held_by(rig, shard, registration).await);
        }
        held
    }

    #[tokio::test]
    async fn a_registration_a_shard_refuses_is_made_on_the_others_and_made_everywhere_when_sent_again()
     {
        let rig = gated();
        let registration = long_lived();
        rig.faults(1).make_unavailable(1_000);

        let registered = rig.router.register(registration.clone()).await;

        assert_eq!(registered.unwrap(), registration.reg_id);
        rig.faults(1).make_unavailable(0);
        assert_eq!(
            holders(&rig, &registration).await,
            vec![true, false, true, true],
            "the shards after the one that refused were asked too"
        );
        rig.router.register(registration.clone()).await.unwrap();
        assert_eq!(holders(&rig, &registration).await, vec![true; 4]);
    }

    #[tokio::test]
    async fn a_renewal_a_shard_refuses_renews_the_others_and_answers_what_they_gave() {
        let rig = gated();
        let registration = Registration {
            lease_ttl: Duration::from_secs(60),
            ..workers()
        };
        rig.router.register(registration.clone()).await.unwrap();
        rig.clock.advance(Duration::from_secs(50)).unwrap();
        rig.faults(1).make_unavailable(1_000);

        let renewed = rig
            .router
            .renew(
                &registration.session_id,
                &[RegRenewal {
                    reg_id: registration.reg_id,
                    advertised_credits: 1,
                }],
            )
            .await;

        assert_eq!(
            renewed.unwrap(),
            vec![LeaseState::Ok {
                expires_at: ts(110_001_000)
            }]
        );
        rig.faults(1).make_unavailable(0);
        rig.clock.advance(Duration::from_secs(20)).unwrap();
        assert_eq!(
            holders(&rig, &registration).await,
            vec![true, false, true, true],
            "the shards the renewal reached hold the registration past its first lease"
        );
    }

    #[tokio::test]
    async fn a_deregistration_a_shard_refuses_removes_it_from_the_others_and_removes_the_rest_when_sent_again()
     {
        let rig = gated();
        let registration = long_lived();
        rig.router.register(registration.clone()).await.unwrap();
        rig.faults(1).make_unavailable(1_000);

        let refused = rig.router.deregister(&registration.reg_id).await;

        assert!(
            matches!(refused, Err(BackendError::NotExecuted { .. })),
            "{refused:?}"
        );
        rig.faults(1).make_unavailable(0);
        assert_eq!(
            holders(&rig, &registration).await,
            vec![false, true, false, false]
        );
        assert_eq!(
            rig.router.deregister(&registration.reg_id).await.unwrap(),
            Deregistration::Removed
        );
        assert_eq!(holders(&rig, &registration).await, vec![false; 4]);
    }
}
