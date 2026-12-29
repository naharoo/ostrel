use crate::test_support::StartDeadline as _;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_backend::types::{
    Admission, CallState, DedupRecordState, DedupSpec, Made, NewCall, NodeInfo, QuotaCheck,
    RateTerms, quota_key_hash,
};
use ostrel_backend::{Backend, BackendError, Clock};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::{NodeId, Ts};
use proptest::prelude::*;

use super::*;
use crate::node_clock::NodeClock;
use crate::quotas::applied::AppliedQuota;
use crate::quotas::definition::{Enforcement, QuotaTerms};
use crate::test_backend::{AdmitGate, AdmitReply, FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{CallSettings, backend_clock, local_clock, new_call};

const SECOND: i64 = 1_000_000;

fn at(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

fn nodes(count: u32) -> NonZeroU32 {
    NonZeroU32::new(count).unwrap()
}

fn rate_terms(rate_per_second: f64, burst: u32) -> RateTerms {
    RateTerms::new(rate_per_second, burst).unwrap()
}

fn rate_demand(name: &str, rate_per_second: f64, burst: u32) -> LocalDemand {
    LocalDemand {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "acme"),
        share: Share::Rate(rate_terms(rate_per_second, burst)),
    }
}

fn slot_demand(name: &str, limit: u32) -> LocalDemand {
    LocalDemand {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "acme"),
        share: Share::Slots(nodes(limit)),
    }
}

fn reserve(
    ledger: &mut LocalLedger,
    demand: &[LocalDemand],
    call_id: CallId,
    now: Ts,
) -> Result<(), Refusal> {
    ledger.reserve(demand, call_id, now, at(now.unix_micros() + 3_600 * SECOND))
}

fn refusal(quota: &str, retry_after: Duration) -> Refusal {
    Refusal {
        quota: quota.to_owned(),
        retry_after,
    }
}

#[test]
fn a_nodes_share_of_a_rate_quota_divides_the_rate_and_the_burst_rounded_down_to_at_least_one() {
    let rate = |rate_per_second, burst| QuotaTerms::Rate {
        rate_per_second,
        burst,
    };

    assert_eq!(
        [
            share(&rate(10.0, 20), nodes(1)),
            share(&rate(10.0, 20), nodes(4)),
            share(&rate(10.0, 5), nodes(4)),
            share(&rate(10.0, 3), nodes(10)),
            share(&rate(10.0, 10), nodes(10)),
            share(&rate(10.0, 11), nodes(10)),
            share(&rate(10.0, 19), nodes(10)),
            share(&rate(10.0, 1), nodes(3)),
            share(&rate(10.0, 8), nodes(3)),
        ],
        [
            rate(10.0, 20),
            rate(2.5, 5),
            rate(2.5, 1),
            rate(1.0, 1),
            rate(1.0, 1),
            rate(1.0, 1),
            rate(1.0, 1),
            rate(10.0 / 3.0, 1),
            rate(10.0 / 3.0, 2),
        ]
    );
}

#[test]
fn a_nodes_share_of_a_concurrency_quota_is_the_limit_divided_and_rounded_up() {
    let slots = |max_in_flight| QuotaTerms::Concurrency { max_in_flight };

    assert_eq!(
        [
            share(&slots(5), nodes(1)),
            share(&slots(5), nodes(2)),
            share(&slots(6), nodes(2)),
            share(&slots(1), nodes(10)),
            share(&slots(10), nodes(3)),
        ],
        [slots(5), slots(3), slots(3), slots(1), slots(4)]
    );
}

#[test]
fn a_rate_admits_its_burst_at_once_and_refuses_the_next_with_the_time_to_wait() {
    let mut ledger = LocalLedger::default();
    let demand = [rate_demand("per-tenant", 10.0, 3)];
    let now = at(1_000 * SECOND);

    let results: Vec<_> = (0..4)
        .map(|_call| reserve(&mut ledger, &demand, CallId::generate(), now))
        .collect();

    assert_eq!(
        results,
        [
            Ok(()),
            Ok(()),
            Ok(()),
            Err(refusal("per-tenant", Duration::from_millis(100)))
        ]
    );
}

#[test]
fn a_refused_call_consumes_nothing_and_is_admitted_exactly_when_its_wait_is_over() {
    let mut ledger = LocalLedger::default();
    let demand = [rate_demand("per-tenant", 10.0, 1)];
    let now = 1_000 * SECOND;
    reserve(&mut ledger, &demand, CallId::generate(), at(now)).unwrap();

    let refused_twice = [
        reserve(&mut ledger, &demand, CallId::generate(), at(now)),
        reserve(&mut ledger, &demand, CallId::generate(), at(now)),
    ]
    .map(|result| result);
    let one_microsecond_early = reserve(&mut ledger, &demand, CallId::generate(), at(now + 99_999));
    let on_time = reserve(&mut ledger, &demand, CallId::generate(), at(now + 100_000));

    assert_eq!(
        refused_twice,
        [
            Err(refusal("per-tenant", Duration::from_millis(100))),
            Err(refusal("per-tenant", Duration::from_millis(100)))
        ]
    );
    assert_eq!(
        one_microsecond_early,
        Err(refusal("per-tenant", Duration::from_micros(1)))
    );
    assert_eq!(on_time, Ok(()));
}

#[test]
fn a_concurrency_quota_refuses_the_call_past_its_limit_with_no_time_to_wait_for() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 2)];
    let now = at(1_000 * SECOND);
    let first = CallId::generate();
    let second = CallId::generate();

    reserve(&mut ledger, &demand, first, now).unwrap();
    reserve(&mut ledger, &demand, second, now).unwrap();
    let third = reserve(&mut ledger, &demand, CallId::generate(), now);

    assert_eq!(third, Err(refusal("per-client", Duration::ZERO)));
    assert_eq!(ledger.holders(quota_key_hash("per-client", "acme")), {
        let mut held = vec![first, second];
        held.sort();
        held
    });
}

#[test]
fn a_call_asking_for_a_slot_it_already_holds_takes_no_second_one() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 1)];
    let call = CallId::generate();
    let now = at(1_000 * SECOND);

    reserve(&mut ledger, &demand, call, now).unwrap();

    assert_eq!(reserve(&mut ledger, &demand, call, now), Ok(()));
}

#[test]
fn releasing_a_call_frees_its_slots() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 1)];
    let now = at(1_000 * SECOND);
    let call = CallId::generate();
    reserve(&mut ledger, &demand, call, now).unwrap();

    ledger.release(call);

    assert_eq!(
        reserve(&mut ledger, &demand, CallId::generate(), now),
        Ok(())
    );
}

#[test]
fn releasing_the_last_call_of_a_rate_gives_back_the_call_it_took() {
    let mut ledger = LocalLedger::default();
    let demand = [rate_demand("per-tenant", 10.0, 1)];
    let now = at(1_000 * SECOND);
    let call = CallId::generate();
    reserve(&mut ledger, &demand, call, now).unwrap();

    ledger.release(call);

    assert_eq!(ledger.rate_tat(quota_key_hash("per-tenant", "acme")), None);
    assert_eq!(
        reserve(&mut ledger, &demand, CallId::generate(), now),
        Ok(())
    );
}

#[test]
fn releasing_a_call_another_has_taken_rate_after_gives_back_exactly_its_own_interval() {
    let mut ledger = LocalLedger::default();
    let demand = [rate_demand("per-tenant", 10.0, 2)];
    let now = at(1_000 * SECOND);
    let first = CallId::generate();
    reserve(&mut ledger, &demand, first, now).unwrap();
    reserve(&mut ledger, &demand, CallId::generate(), now).unwrap();

    ledger.release(first);

    assert_eq!(
        ledger.rate_tat(quota_key_hash("per-tenant", "acme")),
        Some(1_000 * SECOND + 100_000)
    );
    assert_eq!(
        [
            reserve(&mut ledger, &demand, CallId::generate(), now),
            reserve(&mut ledger, &demand, CallId::generate(), now),
        ],
        [
            Ok(()),
            Err(refusal("per-tenant", Duration::from_millis(100)))
        ]
    );
}

#[test]
fn releasing_a_call_after_a_quiet_spell_leaves_the_arrival_the_later_call_alone_makes() {
    let mut ledger = LocalLedger::default();
    let demand = [rate_demand("per-tenant", 10.0, 1)];
    let first = CallId::generate();
    reserve(&mut ledger, &demand, first, at(1_000 * SECOND)).unwrap();
    reserve(&mut ledger, &demand, CallId::generate(), at(1_010 * SECOND)).unwrap();

    ledger.release(first);

    assert_eq!(
        ledger.rate_tat(quota_key_hash("per-tenant", "acme")),
        Some(1_010 * SECOND + 100_000)
    );
}

#[test]
fn a_call_that_asks_again_takes_neither_rate_nor_slot_a_second_time() {
    let mut ledger = LocalLedger::default();
    let demand = [
        rate_demand("per-tenant", 10.0, 2),
        slot_demand("per-client", 1),
    ];
    let now = at(1_000 * SECOND);
    let call = CallId::generate();
    reserve(&mut ledger, &demand, call, now).unwrap();

    let again = reserve(&mut ledger, &demand, call, now);

    assert_eq!(again, Ok(()));
    assert_eq!(
        ledger.rate_tat(quota_key_hash("per-tenant", "acme")),
        Some(1_000 * SECOND + 100_000)
    );
    assert_eq!(
        ledger.holders(quota_key_hash("per-client", "acme")),
        vec![call]
    );
}

#[test]
fn releasing_a_call_the_ledger_does_not_know_changes_nothing() {
    let mut ledger = LocalLedger::default();
    let demand = [rate_demand("per-tenant", 10.0, 2)];
    reserve(&mut ledger, &demand, CallId::generate(), at(1_000 * SECOND)).unwrap();

    ledger.release(CallId::generate());

    assert_eq!(
        ledger.rate_tat(quota_key_hash("per-tenant", "acme")),
        Some(1_000 * SECOND + 100_000)
    );
}

#[test]
fn a_settled_call_keeps_what_it_took_and_cannot_be_released() {
    let mut ledger = LocalLedger::default();
    let demand = [
        rate_demand("per-tenant", 10.0, 2),
        slot_demand("per-client", 1),
    ];
    let call = CallId::generate();
    reserve(&mut ledger, &demand, call, at(1_000 * SECOND)).unwrap();
    ledger.settle(call);

    ledger.release(call);

    assert_eq!(
        ledger.rate_tat(quota_key_hash("per-tenant", "acme")),
        Some(1_000 * SECOND + 100_000)
    );
    assert_eq!(
        ledger.holders(quota_key_hash("per-client", "acme")),
        vec![call]
    );
}

#[test]
fn releasing_only_the_slots_of_a_call_keeps_the_rate_it_spent() {
    let mut ledger = LocalLedger::default();
    let demand = [
        rate_demand("per-tenant", 10.0, 2),
        slot_demand("per-client", 1),
    ];
    let call = CallId::generate();
    reserve(&mut ledger, &demand, call, at(1_000 * SECOND)).unwrap();

    ledger.release_slots(call);
    ledger.release(call);

    assert_eq!(
        ledger.rate_tat(quota_key_hash("per-tenant", "acme")),
        Some(1_000 * SECOND + 100_000)
    );
    assert_eq!(ledger.holders(quota_key_hash("per-client", "acme")), vec![]);
}

#[test]
fn a_slot_is_prunable_only_once_its_call_is_settled_and_every_slot_of_the_key_is_taken() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 2)];
    let key = quota_key_hash("per-client", "acme");
    let now = at(1_000 * SECOND);
    let first = CallId::generate();
    let second = CallId::generate();
    reserve(&mut ledger, &demand, first, now).unwrap();
    let below_the_limit = ledger.prunable_holders(key, nodes(2), None, usize::MAX);
    reserve(&mut ledger, &demand, second, now).unwrap();
    let both_in_flight = ledger.prunable_holders(key, nodes(2), None, usize::MAX);
    ledger.settle(first);

    assert_eq!(
        (
            below_the_limit,
            both_in_flight,
            ledger.prunable_holders(key, nodes(2), None, usize::MAX)
        ),
        (vec![], vec![], vec![first])
    );
}

#[test]
fn a_slot_of_a_call_whose_deadline_has_passed_while_its_admission_is_in_flight_is_not_settled() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 2)];
    let key = quota_key_hash("per-client", "acme");
    let in_flight = CallId::generate();
    ledger
        .reserve(&demand, in_flight, at(1_000 * SECOND), at(1_030 * SECOND))
        .unwrap();
    reserve(
        &mut ledger,
        &[slot_demand("other", 1)],
        CallId::generate(),
        at(1_030 * SECOND),
    )
    .unwrap();

    assert_eq!(
        ledger.prunable_holders(key, nodes(2), None, usize::MAX),
        vec![]
    );
    ledger.release(in_flight);
    assert_eq!(ledger.holders(key), vec![]);
}

#[test]
fn a_slot_of_a_call_whose_deadline_has_passed_is_settled_by_the_next_reservation() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 2)];
    let key = quota_key_hash("per-client", "acme");
    let lost = CallId::generate();
    ledger
        .reserve(&demand, lost, at(1_000 * SECOND), at(1_030 * SECOND))
        .unwrap();
    ledger.end_flight(lost);
    ledger
        .reserve(
            &demand,
            CallId::generate(),
            at(1_029 * SECOND + 999_999),
            at(1_100 * SECOND),
        )
        .unwrap();
    let before = ledger.prunable_holders(key, nodes(2), None, usize::MAX);
    reserve(
        &mut ledger,
        &[slot_demand("other", 1)],
        CallId::generate(),
        at(1_030 * SECOND),
    )
    .unwrap();

    assert_eq!(
        (
            before,
            ledger.prunable_holders(key, nodes(2), None, usize::MAX)
        ),
        (vec![], vec![lost])
    );
}

#[test]
fn a_call_one_quota_refuses_consumes_nothing_of_the_others() {
    let mut ledger = LocalLedger::default();
    let held = [slot_demand("per-client", 1)];
    let both = [
        rate_demand("per-tenant", 10.0, 1),
        slot_demand("per-client", 1),
    ];
    let now = at(1_000 * SECOND);
    reserve(&mut ledger, &held, CallId::generate(), now).unwrap();

    let refused = reserve(&mut ledger, &both, CallId::generate(), now);
    let rate_alone = reserve(
        &mut ledger,
        &[rate_demand("per-tenant", 10.0, 1)],
        CallId::generate(),
        now,
    );

    assert_eq!(refused, Err(refusal("per-client", Duration::ZERO)));
    assert_eq!(rate_alone, Ok(()));
}

#[test]
fn the_first_quota_of_the_call_that_refuses_is_the_one_named() {
    let mut ledger = LocalLedger::default();
    let both = [
        slot_demand("per-client", 1),
        rate_demand("per-tenant", 10.0, 1),
    ];
    let now = at(1_000 * SECOND);
    reserve(&mut ledger, &both, CallId::generate(), now).unwrap();

    let refused = reserve(&mut ledger, &both, CallId::generate(), now);

    assert_eq!(refused, Err(refusal("per-client", Duration::ZERO)));
}

#[test]
fn dropping_the_slots_of_calls_that_ended_frees_them() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 2)];
    let now = at(1_000 * SECOND);
    let ended = CallId::generate();
    let running = CallId::generate();
    reserve(&mut ledger, &demand, ended, now).unwrap();
    reserve(&mut ledger, &demand, running, now).unwrap();
    let key = quota_key_hash("per-client", "acme");
    ledger.settle(ended);
    ledger.settle(running);

    ledger.drop_slots(key, &[ended]);

    assert_eq!(ledger.holders(key), vec![running]);
}

#[test]
fn the_slot_of_a_call_whose_admission_is_in_flight_is_not_dropped() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 1)];
    let in_flight = CallId::generate();
    reserve(&mut ledger, &demand, in_flight, at(1_000 * SECOND)).unwrap();
    let key = quota_key_hash("per-client", "acme");

    ledger.drop_slots(key, &[in_flight]);

    assert_eq!(ledger.holders(key), vec![in_flight]);
}

proptest! {
    #[test]
    fn a_local_rate_never_admits_more_than_its_burst_plus_what_its_rate_allows_over_the_time_it_ran(
        rate_per_second in 0.5_f64..2_000.0,
        burst in 1_u32..20,
        gaps in proptest::collection::vec(0_i64..400_000, 1..120),
    ) {
        let terms = rate_terms(rate_per_second, burst);
        let demand = [LocalDemand {
            name: "limited".to_owned(),
            key_hash: quota_key_hash("limited", "acme"),
            share: Share::Rate(terms),
        }];
        let mut ledger = LocalLedger::default();
        let start = 1_000 * SECOND;
        let mut now = start;
        let mut admitted = 0_i64;
        for gap in gaps {
            now += gap;
            if reserve(&mut ledger, &demand, CallId::generate(), at(now)).is_ok() {
                admitted += 1;
            }
        }

        let allowed = i64::from(burst) + (now - start) / terms.interval_micros();
        prop_assert!(admitted <= allowed, "{admitted} admitted, {allowed} allowed");
    }

    #[test]
    fn a_refused_call_that_waits_the_time_it_was_told_is_admitted_and_one_microsecond_earlier_is_not(
        rate_per_second in 0.5_f64..2_000.0,
        burst in 1_u32..10,
        calls in 1_u32..30,
    ) {
        let demand = [rate_demand("limited", rate_per_second, burst)];
        let mut ledger = LocalLedger::default();
        let now = 1_000 * SECOND;
        for _call in 0..calls {
            let _outcome = reserve(&mut ledger, &demand, CallId::generate(), at(now));
        }

        if let Err(refused) = reserve(&mut ledger, &demand, CallId::generate(), at(now)) {
            let wait = i64::try_from(refused.retry_after.as_micros()).unwrap();
            let early = reserve(&mut ledger, &demand, CallId::generate(), at(now + wait - 1));
            prop_assert_eq!(early, Err(refusal("limited", Duration::from_micros(1))));
            prop_assert!(reserve(&mut ledger, &demand, CallId::generate(), at(now + wait)).is_ok());
        }
    }
}

#[derive(Debug, Clone)]
enum RateStep {
    /// A call arrives `gap` microseconds after the latest arrival, or before it when the gap is negative.
    Reserve {
        gap: i64,
    },
    Release {
        which: usize,
    },
    Settle {
        which: usize,
    },
}

fn rate_step() -> impl Strategy<Value = RateStep> {
    prop_oneof![
        4 => (-300_000_i64..1_500_000).prop_map(|gap| RateStep::Reserve { gap }),
        1 => (0_usize..64).prop_map(|which| RateStep::Release { which }),
        1 => (0_usize..64).prop_map(|which| RateStep::Settle { which }),
    ]
}

/// A reference GCRA that only ever sees the calls kept, in the order they were admitted: the arrival time it
/// holds after them, and whether a call arriving at `at` passes.
struct Reference {
    interval: i64,
    tolerance: i64,
}

impl Reference {
    fn tat(&self, kept: &[i64]) -> Option<i64> {
        let mut tat: Option<i64> = None;
        for at in kept {
            tat = Some(tat.map_or(*at, |tat| tat.max(*at)) + self.interval);
        }
        tat
    }

    fn passes(&self, kept: &[i64], at: i64) -> bool {
        let tat = self.tat(kept).map_or(at, |tat| tat.max(at));
        at >= tat - self.tolerance
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    #[test]
    fn the_ledger_admits_exactly_what_a_reference_admits_for_the_calls_it_kept_whatever_the_order_of_arrivals_and_give_backs(
        rate_per_second in 0.5_f64..5.0,
        burst in 1_u32..5,
        steps in proptest::collection::vec(rate_step(), 1..80),
    ) {
        let terms = rate_terms(rate_per_second, burst);
        let reference = Reference {
            interval: terms.interval_micros(),
            tolerance: terms.tolerance_micros(),
        };
        let key = quota_key_hash("limited", "acme");
        let demand = [rate_demand("limited", rate_per_second, burst)];
        let mut ledger = LocalLedger::default();
        let mut latest: Option<i64> = None;
        let mut previous = 1_000 * SECOND;
        let mut live: Vec<(CallId, i64, bool)> = Vec::new();
        for step in steps {
            match step {
                RateStep::Reserve { gap } => {
                    previous += gap;
                    let arrival = latest.map_or(previous, |latest| latest.max(previous));
                    latest = Some(arrival);
                    let kept: Vec<i64> = live.iter().map(|(_, at, _)| *at).collect();
                    let expected = reference.passes(&kept, arrival);
                    let call = CallId::generate();
                    let answered = reserve(&mut ledger, &demand, call, at(previous));
                    prop_assert_eq!(answered.is_ok(), expected, "a call arriving at {} behind {:?}", arrival, kept);
                    if answered.is_ok() {
                        live.push((call, arrival, false));
                    }
                }
                RateStep::Release { which } if !live.is_empty() => {
                    let index = which % live.len();
                    ledger.release(live[index].0);
                    if !live[index].2 {
                        live.remove(index);
                    }
                }
                RateStep::Settle { which } if !live.is_empty() => {
                    let index = which % live.len();
                    ledger.settle(live[index].0);
                    live[index].2 = true;
                }
                RateStep::Release { .. } | RateStep::Settle { .. } => {}
            }
            let kept: Vec<i64> = live.iter().map(|(_, at, _)| *at).collect();
            let now = latest.unwrap_or(0);
            let held = |tat: Option<i64>| tat.map_or(now, |tat| tat.max(now));
            prop_assert_eq!(held(ledger.rate_tat(key)), held(reference.tat(&kept)));
        }
    }
}

#[test]
fn a_call_arriving_before_one_the_ledger_has_seen_is_decided_as_arriving_with_it() {
    let demand = [rate_demand("limited", 1.0, 1)];
    let mut ledger = LocalLedger::default();
    reserve(&mut ledger, &demand, CallId::generate(), at(10 * SECOND)).unwrap();

    let early = reserve(&mut ledger, &demand, CallId::generate(), at(9 * SECOND));

    assert_eq!(early, Err(refusal("limited", Duration::from_secs(1))));
}

#[test]
fn a_call_whose_admission_is_in_flight_when_its_deadline_passes_gives_back_what_it_took_when_it_is_throttled()
 {
    let demand = [rate_demand("limited", 0.1, 100)];
    let mut ledger = LocalLedger::default();
    let first = CallId::generate();
    ledger
        .reserve(
            &demand,
            first,
            at(1_000 * SECOND),
            at(1_000 * SECOND + SECOND / 2),
        )
        .unwrap();
    reserve(&mut ledger, &demand, CallId::generate(), at(1_001 * SECOND)).unwrap();

    ledger.release(first);

    assert_eq!(
        ledger.rate_tat(quota_key_hash("limited", "acme")),
        Some(1_001 * SECOND + 10 * SECOND),
        "only the second call's arrival is left"
    );
}

#[test]
fn a_rate_key_whose_arrival_time_has_passed_is_forgotten_and_one_still_ahead_is_kept() {
    let mut ledger = LocalLedger::default();
    let now = 1_000 * SECOND;
    for sku in 0..50 {
        let demand = [LocalDemand {
            name: "per-sku".to_owned(),
            key_hash: quota_key_hash("per-sku", &format!("sku-{sku}")),
            share: Share::Rate(rate_terms(1.0, 1)),
        }];
        let call = CallId::generate();
        reserve(&mut ledger, &demand, call, at(now)).unwrap();
        ledger.settle(call);
    }
    let busy = [rate_demand("busy", 0.001, 1)];
    let busy_call = CallId::generate();
    reserve(&mut ledger, &busy, busy_call, at(now)).unwrap();
    ledger.settle(busy_call);

    let next = [rate_demand("next", 1.0, 1)];
    reserve(&mut ledger, &next, CallId::generate(), at(now + 2 * SECOND)).unwrap();

    let mut kept: Vec<_> = ledger.rates.keys().copied().collect();
    kept.sort_unstable();
    let mut expected = vec![
        quota_key_hash("busy", "acme"),
        quota_key_hash("next", "acme"),
    ];
    expected.sort_unstable();
    assert_eq!(kept, expected);
}

fn settled_calls(ledger: &mut LocalLedger, demand: &[LocalDemand], count: usize) -> Vec<CallId> {
    let mut calls: Vec<CallId> = (0..count).map(|_| CallId::generate()).collect();
    for call in &calls {
        reserve(ledger, demand, *call, at(1_000 * SECOND)).unwrap();
        ledger.settle(*call);
    }
    calls.sort_unstable();
    calls
}

#[test]
fn a_sweep_reads_the_settled_holders_after_its_cursor_and_wraps_to_the_start_once() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 10)];
    let key = quota_key_hash("per-client", "acme");
    let calls = settled_calls(&mut ledger, &demand, 5);
    let holder = |index: usize| (key, calls[index]);

    let read = |after: Option<([u8; 32], CallId)>, reads: usize| {
        ledger.settled_holders(after.as_ref(), reads)
    };

    assert_eq!(read(None, 2), vec![holder(0), holder(1)]);
    assert_eq!(read(Some(holder(1)), 2), vec![holder(2), holder(3)]);
    assert_eq!(read(Some(holder(3)), 2), vec![holder(4), holder(0)]);
    assert_eq!(read(Some(holder(4)), 2), vec![holder(0), holder(1)]);
    assert_eq!(
        read(Some(holder(2)), 10),
        vec![holder(3), holder(4), holder(0), holder(1), holder(2)],
        "every holder once, whatever the number of reads asked"
    );
    assert_eq!(read(None, 0), vec![]);
}

#[test]
fn a_sweep_reads_no_holder_whose_admission_is_not_over() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 10)];
    let key = quota_key_hash("per-client", "acme");
    let settled = settled_calls(&mut ledger, &demand, 1);
    reserve(&mut ledger, &demand, CallId::generate(), at(1_000 * SECOND)).unwrap();

    assert_eq!(ledger.settled_holders(None, 10), vec![(key, settled[0])]);
}

#[test]
fn a_prune_reads_the_holders_after_its_cursor_up_to_its_reads_and_wraps() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 5)];
    let key = quota_key_hash("per-client", "acme");
    let calls = settled_calls(&mut ledger, &demand, 5);

    let read =
        |after: Option<CallId>, reads: usize| ledger.prunable_holders(key, nodes(5), after, reads);

    assert_eq!(read(None, 2), vec![calls[0], calls[1]]);
    assert_eq!(read(Some(calls[1]), 2), vec![calls[2], calls[3]]);
    assert_eq!(read(Some(calls[3]), 2), vec![calls[4], calls[0]]);
    assert_eq!(read(Some(calls[4]), 0), vec![]);
}

#[test]
fn two_admissions_of_one_call_are_both_in_flight_until_each_has_ended() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 2)];
    let key = quota_key_hash("per-client", "acme");
    let call = CallId::generate();
    ledger
        .reserve(&demand, call, at(1_000 * SECOND), at(1_030 * SECOND))
        .unwrap();
    ledger
        .reserve(&demand, call, at(1_001 * SECOND), at(1_030 * SECOND))
        .unwrap();
    ledger.end_flight(call);
    let after_the_other_it_ends = |ledger: &mut LocalLedger, other: &str| {
        reserve(
            ledger,
            &[slot_demand(other, 1)],
            CallId::generate(),
            at(1_031 * SECOND),
        )
        .unwrap();
        ledger.prunable_holders(key, nodes(1), None, usize::MAX)
    };

    let one_still_in_flight = after_the_other_it_ends(&mut ledger, "first");
    ledger.end_flight(call);
    let none_in_flight = after_the_other_it_ends(&mut ledger, "second");

    assert_eq!(
        (one_still_in_flight, none_in_flight),
        (vec![], vec![call]),
        "what the call took is settled by its deadline only once no admission of it is in flight"
    );
}

struct Node {
    backend: FakeBackend,
    local: Arc<ostrel_backend::ManualClock>,
    clock: NodeClock,
    quotas: LocalQuotas,
}

async fn node_of_a_cluster_of(live_nodes: u32) -> Node {
    let backend = FakeBackend::new(backend_clock());
    for _node in 0..live_nodes {
        join(&backend).await;
    }
    let local = local_clock();
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .unwrap();
    Node {
        backend,
        local,
        clock,
        quotas: LocalQuotas::default(),
    }
}

async fn join(backend: &FakeBackend) -> NodeId {
    let node_id = NodeId::generate();
    backend
        .node_heartbeat(
            &NodeInfo {
                node_id,
                version: "test".to_owned(),
                started_at: backend_clock().now(),
                counts: None,
                lease_ends_at: None,
            },
            Duration::from_hours(1),
        )
        .await
        .unwrap();
    node_id
}

fn local_rate(name: &str, key: &str, rate_per_second: f64, burst: u32) -> AppliedQuota {
    AppliedQuota {
        name: name.to_owned(),
        owner: None,
        key: key.to_owned(),
        anonymous: false,
        terms: QuotaTerms::Rate {
            rate_per_second,
            burst,
        },
        enforcement: Enforcement::Local,
    }
}

fn local_slots(name: &str, key: &str, max_in_flight: u32) -> AppliedQuota {
    AppliedQuota {
        name: name.to_owned(),
        owner: None,
        key: key.to_owned(),
        anonymous: false,
        terms: QuotaTerms::Concurrency { max_in_flight },
        enforcement: Enforcement::Local,
    }
}

fn a_call(node: &Node) -> NewCall {
    new_call(CallSettings::default(), node.clock.backend_now().unwrap())
}

async fn admit(node: &Node, quotas: &[AppliedQuota]) -> Result<Admission, LocalAdmitError> {
    node.quotas
        .admit(&node.backend, &node.clock, quotas, a_call(node))
        .await
}

fn admitted(admission: &Result<Admission, LocalAdmitError>) -> bool {
    matches!(admission, Ok(Admission::Admitted { .. }))
}

fn throttled(quota: &str, retry_after: Duration) -> (String, Duration) {
    (quota.to_owned(), retry_after)
}

fn throttle_of(answer: &Result<Admission, LocalAdmitError>) -> Option<(String, Duration)> {
    match answer {
        Ok(Admission::Throttled { quota, retry_after }) => Some((quota.clone(), *retry_after)),
        _ => None,
    }
}

#[tokio::test]
async fn a_node_of_two_admits_half_the_burst_of_a_local_rate_and_throttles_the_next_call_before_the_backend()
 {
    let node = node_of_a_cluster_of(2).await;
    let quotas = [local_rate("per-tenant", "acme", 10.0, 4)];

    let answers = [
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
    ];

    assert_eq!((admitted(&answers[0]), admitted(&answers[1])), (true, true));
    assert_eq!(
        throttle_of(&answers[2]),
        Some(throttled("per-tenant", Duration::from_millis(200)))
    );
    assert_eq!(
        node.backend.admitted().len(),
        2,
        "the third never reached the Backend"
    );
}

#[tokio::test]
async fn a_node_alone_in_its_cluster_gets_the_whole_quota() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_rate("per-tenant", "acme", 10.0, 3)];

    let answers = [
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
    ];

    assert_eq!(answers.each_ref().map(admitted), [true, true, true, false]);
}

#[tokio::test]
async fn a_cluster_the_backend_lists_no_node_of_counts_as_one_node() {
    let node = node_of_a_cluster_of(0).await;
    let quotas = [local_rate("per-tenant", "acme", 10.0, 2)];

    let answers = [admit(&node, &quotas).await, admit(&node, &quotas).await];

    assert_eq!(answers.each_ref().map(admitted), [true, true]);
}

#[tokio::test]
async fn the_node_count_is_read_once_and_again_only_after_ten_seconds() {
    let node = node_of_a_cluster_of(2).await;
    let quotas = [local_rate("per-tenant", "acme", 100.0, 100)];
    admit(&node, &quotas).await.unwrap();
    admit(&node, &quotas).await.unwrap();
    let reads = |node: &Node| {
        node.backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Nodes))
            .count()
    };
    let first_two = reads(&node);
    join(&node.backend).await;
    node.local
        .advance(Duration::from_secs(10) - Duration::from_micros(1))
        .unwrap();
    admit(&node, &quotas).await.unwrap();
    let just_before = reads(&node);
    node.local.advance(Duration::from_micros(1)).unwrap();
    admit(&node, &quotas).await.unwrap();
    let on_time = reads(&node);

    assert_eq!((first_two, just_before, on_time), (1, 0, 1));
}

#[tokio::test]
async fn a_node_count_that_rises_shrinks_the_share_a_ledger_that_is_already_full_keeps_its_holders()
{
    let node = node_of_a_cluster_of(2).await;
    let quotas = [local_slots("per-client", "orders-app", 4)];
    let first = admit(&node, &quotas).await;
    let second = admit(&node, &quotas).await;
    join(&node.backend).await;
    join(&node.backend).await;
    node.local.advance(NODE_COUNT_REFRESH).unwrap();

    let third = admit(&node, &quotas).await;
    let holders = node
        .backend
        .admitted()
        .iter()
        .filter(|(call, _)| matches!(first, Ok(Admission::Admitted { call_id, .. }) if call_id == call.call_id)
            || matches!(second, Ok(Admission::Admitted { call_id, .. }) if call_id == call.call_id))
        .count();

    assert_eq!(
        throttle_of(&third),
        Some(throttled("per-client", Duration::ZERO)),
        "a share of one is taken by the two calls that were admitted under a share of two"
    );
    assert_eq!(holders, 2, "the calls already admitted are not cancelled");
}

#[tokio::test]
async fn a_node_count_that_falls_widens_the_share_and_admits_where_it_throttled() {
    let node = node_of_a_cluster_of(1).await;
    let mut others = Vec::new();
    for _node in 0..3 {
        others.push(join(&node.backend).await);
    }
    let quotas = [local_slots("per-client", "orders-app", 4)];
    let first = admit(&node, &quotas).await;
    let refused = admit(&node, &quotas).await;
    for other in &others {
        node.backend.node_leave(other).await.unwrap();
    }
    node.local.advance(NODE_COUNT_REFRESH).unwrap();

    let after = admit(&node, &quotas).await;

    assert_eq!(
        (admitted(&first), throttle_of(&refused), admitted(&after)),
        (true, Some(throttled("per-client", Duration::ZERO)), true)
    );
}

#[tokio::test]
async fn a_node_count_that_cannot_be_read_keeps_the_last_one_read() {
    let node = node_of_a_cluster_of(2).await;
    let quotas = [local_rate("per-tenant", "acme", 10.0, 4)];
    admit(&node, &quotas).await.unwrap();
    node.local.advance(Duration::from_secs(10)).unwrap();
    node.backend.fail(FailingMethod::Nodes, 1);

    let answers = [
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
    ];

    assert_eq!(answers.each_ref().map(admitted), [true, true, false]);
}

#[tokio::test]
async fn a_node_count_that_cannot_be_read_at_first_counts_as_one_node() {
    let node = node_of_a_cluster_of(3).await;
    node.backend.fail(FailingMethod::Nodes, 4);
    let quotas = [local_rate("per-tenant", "acme", 10.0, 3)];

    let answers = [
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
        admit(&node, &quotas).await,
    ];

    assert_eq!(answers.each_ref().map(admitted), [true, true, true, false]);
}

#[tokio::test]
async fn the_quotas_a_backend_enforces_are_left_to_it() {
    let node = node_of_a_cluster_of(2).await;
    let exact = AppliedQuota {
        enforcement: Enforcement::Exact,
        ..local_rate("per-tenant", "acme", 10.0, 2)
    };

    let answers = [
        admit(&node, std::slice::from_ref(&exact)).await,
        admit(&node, std::slice::from_ref(&exact)).await,
        admit(&node, std::slice::from_ref(&exact)).await,
    ];

    assert_eq!(answers.each_ref().map(admitted), [true, true, true]);
}

#[tokio::test]
async fn a_slot_is_held_while_the_call_runs_and_the_call_past_the_limit_is_throttled_with_no_wait()
{
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];

    let first = admit(&node, &quotas).await;
    let second = admit(&node, &quotas).await;

    assert_eq!(
        (admitted(&first), throttle_of(&second)),
        (true, Some(throttled("per-client", Duration::ZERO)))
    );
}

#[tokio::test]
async fn the_slots_of_calls_that_ended_are_forgotten_by_the_next_admission_after_the_node_count_refresh_whatever_their_limit()
 {
    let node = node_of_a_cluster_of(1).await;
    let mut ended = Vec::new();
    for client in 0..30 {
        let quotas = [local_slots("per-client", &format!("client-{client}"), 5)];
        let Ok(Admission::Admitted { call_id, .. }) = admit(&node, &quotas).await else {
            panic!("the call of client {client} is admitted");
        };
        ended.push(call_id);
    }
    let live = [local_slots("per-client", "client-live", 5)];
    let Ok(Admission::Admitted {
        call_id: still_running,
        ..
    }) = admit(&node, &live).await
    else {
        panic!("the live client's call is admitted");
    };
    for call_id in &ended {
        node.backend.lose_record(*call_id);
    }
    node.local.advance(NODE_COUNT_REFRESH).unwrap();

    admit(&node, &[local_slots("per-client", "client-new", 5)])
        .await
        .unwrap();

    let held = node.quotas.state().ledger.slots.len();
    assert_eq!(held, 2, "the live client's slot and the new client's");
    assert_eq!(
        node.quotas.state().ledger.holders(live[0].key_hash()),
        vec![still_running]
    );
}

#[tokio::test]
async fn an_admission_dropped_before_the_backend_answered_keeps_its_slot_only_until_its_deadline_has_passed()
 {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let (gate, held) = held_admit(AdmitReply::Apply);
    node.backend.script_admits([held]);
    let call = a_call(&node);
    let deadline = call.deadline();
    tokio::select! {
        _dropped = node.quotas.admit(&node.backend, &node.clock, &quotas, call) => {
            panic!("the admission is held");
        }
        () = gate.entered() => {}
    }
    let during = admit(&node, &quotas).await;
    let past = deadline.unix_micros() - node.clock.backend_now().unwrap().unix_micros();
    node.local
        .advance(Duration::from_micros(u64::try_from(past).unwrap()))
        .unwrap();

    let after = admit(&node, &quotas).await;

    assert_eq!(
        throttle_of(&during),
        Some(throttled("per-client", Duration::ZERO))
    );
    assert!(admitted(&after), "{after:?}");
}

#[tokio::test]
async fn the_slot_of_a_call_that_ended_is_free_again_when_the_limit_is_reached() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let Ok(Admission::Admitted { call_id, .. }) = admit(&node, &quotas).await else {
        panic!("the first call is admitted");
    };
    let mut record = node.backend.call(&call_id).await.unwrap().unwrap();
    record.state = CallState::Completed;
    node.backend.set_record(call_id, record);

    let next = admit(&node, &quotas).await;

    assert!(admitted(&next), "{next:?}");
}

#[tokio::test]
async fn the_slot_of_a_call_the_backend_no_longer_holds_is_free_again_when_the_limit_is_reached() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let Ok(Admission::Admitted { call_id, .. }) = admit(&node, &quotas).await else {
        panic!("the first call is admitted");
    };
    node.backend.lose_record(call_id);

    let next = admit(&node, &quotas).await;

    assert!(admitted(&next), "{next:?}");
}

#[tokio::test]
async fn a_slot_whose_call_cannot_be_read_is_kept() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    admit(&node, &quotas).await.unwrap();
    node.backend.fail(FailingMethod::Call, 1);

    let next = admit(&node, &quotas).await;

    assert_eq!(
        throttle_of(&next),
        Some(throttled("per-client", Duration::ZERO))
    );
}

#[tokio::test]
async fn a_call_the_backend_attaches_to_another_holds_no_slot_and_still_spent_its_rate() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [
        local_rate("per-tenant", "acme", 10.0, 2),
        local_slots("per-client", "orders-app", 1),
    ];
    node.backend
        .script_admits([AdmitReply::Answer(Admission::Attached {
            call_id: CallId::generate(),
            record_state: DedupRecordState::InFlight,
            made: Made::New,
        })]);

    let attached = admit(&node, &quotas).await;
    let next = admit(&node, &quotas).await;
    let after_that = admit(&node, &quotas).await;

    assert!(matches!(attached, Ok(Admission::Attached { .. })));
    assert!(admitted(&next), "the slot the attach never held is free");
    assert_eq!(
        throttle_of(&after_that),
        Some(throttled("per-tenant", Duration::from_millis(100))),
        "the attach and the next call spent the burst of two"
    );
}

#[tokio::test]
async fn a_call_the_backend_finds_in_conflict_holds_no_slot_and_still_spent_its_rate() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [
        local_rate("per-tenant", "acme", 10.0, 2),
        local_slots("per-client", "orders-app", 1),
    ];
    node.backend
        .script_admits([AdmitReply::Answer(Admission::Conflict {
            call_id: CallId::generate(),
            made: Made::New,
        })]);

    let conflicting = admit(&node, &quotas).await;
    let next = admit(&node, &quotas).await;
    let after_that = admit(&node, &quotas).await;

    assert!(matches!(conflicting, Ok(Admission::Conflict { .. })));
    assert!(admitted(&next), "the slot the conflict never held is free");
    assert_eq!(
        throttle_of(&after_that),
        Some(throttled("per-tenant", Duration::from_millis(100))),
        "the conflict and the next call spent the burst of two"
    );
}

#[tokio::test]
async fn a_call_the_backend_proves_it_never_admitted_gives_back_its_rate() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_rate("per-tenant", "acme", 10.0, 1)];
    node.backend.script_admits([AdmitReply::NotExecuted]);

    let failed = admit(&node, &quotas).await;
    let next = admit(&node, &quotas).await;

    assert!(
        matches!(
            failed,
            Err(LocalAdmitError::Backend(BackendError::NotExecuted { .. }))
        ),
        "{failed:?}"
    );
    assert!(admitted(&next), "{next:?}");
}

#[tokio::test]
async fn a_call_whose_admission_may_have_run_keeps_its_rate() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_rate("per-tenant", "acme", 10.0, 1)];
    node.backend
        .script_admits([AdmitReply::Ambiguous { executed: true }]);

    let ambiguous = admit(&node, &quotas).await;
    let next = admit(&node, &quotas).await;

    assert!(
        matches!(
            ambiguous,
            Err(LocalAdmitError::Backend(BackendError::Ambiguous { .. }))
        ),
        "{ambiguous:?}"
    );
    assert_eq!(
        throttle_of(&next),
        Some(throttled("per-tenant", Duration::from_millis(100)))
    );
}

#[tokio::test]
async fn the_records_of_the_holders_are_read_only_when_every_slot_of_the_quota_is_taken() {
    let node = node_of_a_cluster_of(2).await;
    let quotas = [local_slots("per-client", "orders-app", 4)];
    let reads = |node: &Node| {
        node.backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Call { .. }))
            .count()
    };
    admit(&node, &quotas).await.unwrap();
    let below_the_limit = reads(&node);
    admit(&node, &quotas).await.unwrap();
    let at_the_limit_of_two = reads(&node);
    let refused = admit(&node, &quotas).await;
    let with_every_slot_taken = reads(&node);

    assert_eq!(
        (below_the_limit, at_the_limit_of_two, with_every_slot_taken),
        (0, 0, 2)
    );
    assert_eq!(
        throttle_of(&refused),
        Some(throttled("per-client", Duration::ZERO))
    );
}

#[tokio::test]
async fn a_call_the_backend_throttles_gives_back_what_the_local_quotas_took() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [
        local_slots("per-client", "orders-app", 1),
        local_rate("per-tenant", "acme", 10.0, 1),
    ];
    node.backend
        .script_admits([AdmitReply::Answer(Admission::Throttled {
            quota: "exact-rate".to_owned(),
            retry_after: Duration::from_secs(3),
        })]);

    let throttled_by_the_backend = admit(&node, &quotas).await;
    let next = admit(&node, &quotas).await;

    assert_eq!(
        throttle_of(&throttled_by_the_backend),
        Some(throttled("exact-rate", Duration::from_secs(3)))
    );
    assert!(admitted(&next), "{next:?}");
}

#[tokio::test]
async fn a_call_the_backend_proves_it_never_admitted_gives_back_what_the_local_quotas_took() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    node.backend.script_admits([AdmitReply::NotExecuted]);

    let failed = admit(&node, &quotas).await;
    let next = admit(&node, &quotas).await;

    assert!(
        matches!(
            failed,
            Err(LocalAdmitError::Backend(BackendError::NotExecuted { .. }))
        ),
        "{failed:?}"
    );
    assert!(admitted(&next), "{next:?}");
}

#[tokio::test]
async fn a_call_whose_admission_may_have_run_keeps_its_slot() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    node.backend
        .script_admits([AdmitReply::Ambiguous { executed: true }]);

    let ambiguous = admit(&node, &quotas).await;
    let next = admit(&node, &quotas).await;

    assert!(
        matches!(
            ambiguous,
            Err(LocalAdmitError::Backend(BackendError::Ambiguous { .. }))
        ),
        "{ambiguous:?}"
    );
    assert_eq!(
        throttle_of(&next),
        Some(throttled("per-client", Duration::ZERO))
    );
}

#[tokio::test]
async fn keys_are_counted_apart() {
    let node = node_of_a_cluster_of(1).await;

    let answers = [
        admit(&node, &[local_slots("per-client", "orders-app", 1)]).await,
        admit(&node, &[local_slots("per-client", "billing-app", 1)]).await,
        admit(&node, &[local_slots("per-user", "orders-app", 1)]).await,
    ];

    assert_eq!(answers.each_ref().map(admitted), [true, true, true]);
}

#[tokio::test]
async fn a_call_with_no_local_quota_goes_straight_to_the_backend_and_reads_no_node() {
    let node = node_of_a_cluster_of(2).await;
    node.backend.take_calls();

    let answer = admit(&node, &[]).await;

    assert!(admitted(&answer));
    assert!(
        !node
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Nodes))
    );
}

#[tokio::test]
async fn what_core_sends_the_backend_is_the_call_as_it_was_given() {
    let node = node_of_a_cluster_of(1).await;
    let call = a_call(&node);
    let sent = QuotaCheck::Concurrency {
        name: "exact-slots".to_owned(),
        key_hash: quota_key_hash("exact-slots", "orders-app"),
        max_in_flight: 4,
    };
    let call = NewCall {
        quotas: vec![sent.clone()],
        ..call
    };

    node.quotas
        .admit(
            &node.backend,
            &node.clock,
            &[local_slots("per-client", "orders-app", 1)],
            call,
        )
        .await
        .unwrap();

    assert_eq!(node.backend.admitted()[0].0.quotas, vec![sent]);
}

fn held_admit(then: AdmitReply) -> (Arc<AdmitGate>, AdmitReply) {
    let gate = Arc::new(AdmitGate::default());
    let reply = AdmitReply::Held {
        gate: Arc::clone(&gate),
        then: Box::new(then),
    };
    (gate, reply)
}

#[tokio::test]
async fn a_slot_reserved_by_a_call_whose_admission_is_in_flight_is_not_free_for_another_call() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let (gate, held) = held_admit(AdmitReply::Apply);
    node.backend.script_admits([held]);

    let (first, second) = tokio::join!(admit(&node, &quotas), async {
        gate.entered().await;
        let second = admit(&node, &quotas).await;
        gate.release();
        second
    });

    assert_eq!(
        throttle_of(&second),
        Some(throttled("per-client", Duration::ZERO))
    );
    assert!(admitted(&first), "{first:?}");
    assert_eq!(node.backend.admitted().len(), 1);
}

#[tokio::test]
async fn the_slot_of_a_call_whose_admission_settled_is_pruned_once_its_record_is_gone() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let (gate, held) = held_admit(AdmitReply::Apply);
    node.backend.script_admits([held]);
    let (first, during) = tokio::join!(admit(&node, &quotas), async {
        gate.entered().await;
        let during = admit(&node, &quotas).await;
        gate.release();
        during
    });
    let Ok(Admission::Admitted { call_id, .. }) = first else {
        panic!("the first call is admitted: {first:?}");
    };
    node.backend.lose_record(call_id);

    let after = admit(&node, &quotas).await;

    assert_eq!(
        throttle_of(&during),
        Some(throttled("per-client", Duration::ZERO))
    );
    assert!(admitted(&after), "{after:?}");
}

#[tokio::test]
async fn a_call_resent_after_an_answer_that_was_lost_takes_its_local_rate_once() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_rate("per-tenant", "acme", 10.0, 2)];
    let call = a_call(&node);
    node.backend
        .script_admits([AdmitReply::Ambiguous { executed: true }]);

    let lost = node
        .quotas
        .admit(&node.backend, &node.clock, &quotas, call.clone())
        .await;
    let resent = node
        .quotas
        .admit(&node.backend, &node.clock, &quotas, call.clone())
        .await;
    let other = admit(&node, &quotas).await;
    let one_too_many = admit(&node, &quotas).await;

    assert!(
        matches!(
            lost,
            Err(LocalAdmitError::Backend(BackendError::Ambiguous { .. }))
        ),
        "{lost:?}"
    );
    assert_eq!(
        resent.unwrap(),
        crate::test_support::admission_of(&call, Made::Replay)
    );
    assert!(admitted(&other), "{other:?}");
    assert_eq!(
        throttle_of(&one_too_many),
        Some(throttled("per-tenant", Duration::from_millis(100))),
        "the resent call and the other one spent the burst of two"
    );
}

#[tokio::test]
async fn a_call_the_backend_throttles_gives_back_its_rate_though_another_call_took_rate_after_it() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_rate("per-tenant", "acme", 10.0, 2)];
    let (gate, held) = held_admit(AdmitReply::Answer(Admission::Throttled {
        quota: "exact-rate".to_owned(),
        retry_after: Duration::from_secs(3),
    }));
    node.backend.script_admits([held]);

    let (throttled_by_the_backend, between) = tokio::join!(admit(&node, &quotas), async {
        gate.entered().await;
        let between = admit(&node, &quotas).await;
        gate.release();
        between
    });
    let next = admit(&node, &quotas).await;
    let one_too_many = admit(&node, &quotas).await;

    assert_eq!(
        throttle_of(&throttled_by_the_backend),
        Some(throttled("exact-rate", Duration::from_secs(3)))
    );
    assert!(admitted(&between), "{between:?}");
    assert!(admitted(&next), "the throttled call's rate was given back");
    assert_eq!(
        throttle_of(&one_too_many),
        Some(throttled("per-tenant", Duration::from_millis(100)))
    );
}

#[derive(Debug)]
struct SteppedClock(Mutex<Ts>);

impl SteppedClock {
    fn set(&self, to: Ts) {
        *self.0.lock().unwrap() = to;
    }
}

impl Clock for SteppedClock {
    fn now(&self) -> Ts {
        *self.0.lock().unwrap()
    }

    fn sleep_until(&self, _until: Ts) -> ostrel_backend::Sleep<'_> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test]
async fn a_node_count_read_in_the_future_of_the_local_clock_is_stale() {
    let backend = FakeBackend::new(backend_clock());
    join(&backend).await;
    let stepped = Arc::new(SteppedClock(Mutex::new(at(1_000 * SECOND))));
    let clock = NodeClock::sync(Arc::clone(&stepped) as Arc<dyn Clock>, &backend)
        .await
        .unwrap();
    let quotas = LocalQuotas::default();
    let slots = [local_rate("per-tenant", "acme", 100.0, 100)];
    let call = |clock: &NodeClock| new_call(CallSettings::default(), clock.backend_now().unwrap());
    quotas
        .admit(&backend, &clock, &slots, call(&clock))
        .await
        .unwrap();
    let reads = |backend: &FakeBackend| {
        backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Nodes))
            .count()
    };
    let first = reads(&backend);
    stepped.set(at(1_000 * SECOND - 1));

    quotas
        .admit(&backend, &clock, &slots, call(&clock))
        .await
        .unwrap();

    assert_eq!((first, reads(&backend)), (1, 1));
}

#[tokio::test]
async fn a_share_that_cannot_be_enforced_is_invalid_and_consumes_nothing() {
    let node = node_of_a_cluster_of(1000).await;
    let quotas = [
        local_slots("per-client", "orders-app", 1),
        local_rate("per-tenant", "acme", 0.00002, 1),
    ];

    let answer = admit(&node, &quotas).await;
    let after = admit(&node, &[local_slots("per-client", "orders-app", 1)]).await;

    let Err(LocalAdmitError::ShareUnenforceable(unenforceable)) = answer else {
        panic!("a share that cannot be enforced is its own error: {answer:?}");
    };
    assert_eq!(
        unenforceable.to_string(),
        "the share of quota `per-tenant` cannot be enforced: a burst at this rate spans more than a year"
    );
    assert!(admitted(&after), "{after:?}");
    assert_eq!(node.backend.admitted().len(), 1);
}

const SWEEP_READS_OF_A_NODE: usize = 1_024;

#[tokio::test]
async fn a_sweep_that_reads_part_of_the_holders_goes_on_where_it_stopped_so_none_is_missed() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 5_000)];
    for _call in 0..SWEEP_READS_OF_A_NODE + 6 {
        admit(&node, &quotas).await.unwrap();
    }
    let key = quotas[0].key_hash();
    let holders = node.quotas.state().ledger.holders(key);
    let ended = &holders[SWEEP_READS_OF_A_NODE..];
    for call_id in ended {
        node.backend.lose_record(*call_id);
    }

    for _sweep in 0..2 {
        node.local.advance(SLOT_SWEEP_INTERVAL).unwrap();
        admit(&node, &quotas).await.unwrap();
    }

    let kept = node.quotas.state().ledger.holders(key);
    assert_eq!(
        kept.iter().filter(|held| ended.contains(held)).count(),
        0,
        "the slots of the six ended calls behind the first thousand are dropped"
    );
    assert_eq!(kept.len(), SWEEP_READS_OF_A_NODE + 2);
}

#[tokio::test]
async fn a_sweep_cut_short_by_the_answer_of_its_admission_goes_on_with_the_next_before_its_interval_is_over()
 {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 100)];
    for _call in 0..3 {
        admit(&node, &quotas).await.unwrap();
    }
    let key = quotas[0].key_hash();
    let ended = node.quotas.state().ledger.holders(key);
    for call_id in &ended {
        node.backend.lose_record(*call_id);
    }
    node.local.advance(SLOT_SWEEP_INTERVAL).unwrap();
    let _held_read = node.backend.hold_next_call_read();

    admit(&node, &quotas).await.unwrap();
    admit(&node, &quotas).await.unwrap();

    let kept = node.quotas.state().ledger.holders(key);
    assert_eq!(
        kept.iter().filter(|held| ended.contains(held)).count(),
        0,
        "the first admission answered before the sweep's first read did, and the next went on with it"
    );
    assert_eq!(kept.len(), 2);
}

#[tokio::test]
async fn the_next_sweep_is_due_an_interval_after_the_last_finished_its_batch_not_after_it_began() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 100)];
    admit(&node, &quotas).await.unwrap();
    node.local.advance(SLOT_SWEEP_INTERVAL).unwrap();
    let (admission_gate, held_admission) = held_admit(AdmitReply::Apply);
    node.backend.script_admits([held_admission]);
    let read_gate = node.backend.hold_next_call_read();

    let (first, ()) = tokio::join!(admit(&node, &quotas), async {
        admission_gate.entered().await;
        node.local.advance(Duration::from_secs(9)).unwrap();
        read_gate.release();
        tokio::time::timeout(Duration::from_secs(5), async {
            while node.quotas.state().sweep_cursor.is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the sweep reads its holder once the read is released");
        admission_gate.release();
    });
    node.local.advance(Duration::from_secs(2)).unwrap();
    node.backend.take_calls();
    let second = admit(&node, &quotas).await;

    assert!(admitted(&first), "{first:?}");
    assert!(admitted(&second), "{second:?}");
    assert!(
        !node
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Call { .. })),
        "the batch finished nine seconds in, so no sweep is due two seconds later"
    );
}

#[tokio::test]
async fn a_sweep_whose_read_is_slow_does_not_delay_the_admission_it_runs_beside() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 100)];
    admit(&node, &quotas).await.unwrap();
    node.local.advance(SLOT_SWEEP_INTERVAL).unwrap();
    let held_read = node.backend.hold_next_call_read();
    node.backend.take_calls();

    let answer = tokio::time::timeout(Duration::from_secs(5), admit(&node, &quotas))
        .await
        .expect("the admission does not wait for the sweep's read");

    assert!(admitted(&answer), "{answer:?}");
    assert!(
        node.backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Call { .. })),
        "the sweep did read a record"
    );
    held_read.release();
}

#[tokio::test]
async fn an_admission_at_a_limit_reads_a_bounded_number_of_holders_and_the_next_goes_on_after_them()
{
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 40)];
    for _call in 0..40 {
        admit(&node, &quotas).await.unwrap();
    }
    let holders = node.quotas.state().ledger.holders(quotas[0].key_hash());
    for call_id in &holders[PRUNE_READS..] {
        node.backend.lose_record(*call_id);
    }
    node.backend.take_calls();
    let reads = |node: &Node| {
        node.backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Call { .. }))
            .count()
    };

    let first = admit(&node, &quotas).await;
    let first_reads = reads(&node);
    let second = admit(&node, &quotas).await;

    assert_eq!(
        throttle_of(&first),
        Some(throttled("per-client", Duration::ZERO)),
        "the first sixteen holders run on, and the ended ones are behind them"
    );
    assert_eq!(first_reads, PRUNE_READS);
    assert!(admitted(&second), "{second:?}");
}

fn rate_key_demand() -> ([LocalDemand; 1], [u8; 32]) {
    (
        [rate_demand("limited", 1_000.0, 1_000)],
        quota_key_hash("limited", "acme"),
    )
}

#[test]
fn a_key_holds_a_bounded_number_of_entries_behind_one_arrival_that_stays_unsettled() {
    let (demand, key) = rate_key_demand();
    let mut ledger = LocalLedger::default();
    let unsettled = CallId::generate();
    reserve(&mut ledger, &demand, unsettled, at(1_000 * SECOND)).unwrap();
    let mut kept = vec![1_000 * SECOND];

    for arrival in 1..=300 {
        let call = CallId::generate();
        let now = 1_000 * SECOND + arrival * 1_000;
        reserve(&mut ledger, &demand, call, at(now)).unwrap();
        ledger.settle(call);
        kept.push(now);
    }

    assert_eq!(ledger.rate_entries(key), 2);
    let interval = rate_terms(1_000.0, 1_000).interval_micros();
    let reference = Reference {
        interval,
        tolerance: 0,
    };
    assert_eq!(ledger.rate_tat(key), reference.tat(&kept));
}

#[test]
fn giving_back_the_arrival_that_stayed_unsettled_leaves_the_time_the_settled_ones_make() {
    let (demand, key) = rate_key_demand();
    let mut ledger = LocalLedger::default();
    let unsettled = CallId::generate();
    reserve(&mut ledger, &demand, unsettled, at(1_000 * SECOND)).unwrap();
    let mut kept = Vec::new();
    for arrival in 1..=300 {
        let call = CallId::generate();
        let now = 1_000 * SECOND + arrival * 1_000;
        reserve(&mut ledger, &demand, call, at(now)).unwrap();
        ledger.settle(call);
        kept.push(now);
    }

    ledger.release(unsettled);

    assert_eq!(ledger.rate_entries(key), 1);
    let reference = Reference {
        interval: rate_terms(1_000.0, 1_000).interval_micros(),
        tolerance: 0,
    };
    assert_eq!(ledger.rate_tat(key), reference.tat(&kept));
}

#[test]
fn settling_the_arrival_that_stayed_unsettled_folds_the_key_to_one_entry() {
    let (demand, key) = rate_key_demand();
    let mut ledger = LocalLedger::default();
    let unsettled = CallId::generate();
    reserve(&mut ledger, &demand, unsettled, at(1_000 * SECOND)).unwrap();
    for arrival in 1..=5 {
        let call = CallId::generate();
        reserve(&mut ledger, &demand, call, at(1_000 * SECOND + arrival)).unwrap();
        ledger.settle(call);
    }
    assert_eq!(ledger.rate_entries(key), 2);

    ledger.settle(unsettled);

    assert_eq!(ledger.rate_entries(key), 1);
}

#[test]
fn a_prune_cursor_goes_with_the_last_holder_of_its_key() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 2)];
    let key = quota_key_hash("per-client", "acme");
    let (first, second) = (CallId::generate(), CallId::generate());
    reserve(&mut ledger, &demand, first, at(1_000 * SECOND)).unwrap();
    reserve(&mut ledger, &demand, second, at(1_000 * SECOND)).unwrap();
    ledger.set_prune_cursor(key, first);

    ledger.release(first);
    assert_eq!(
        (ledger.prune_cursor(key), ledger.prune_cursor_count()),
        (Some(first), 1),
        "a holder remains"
    );
    ledger.release(second);

    assert_eq!(
        (ledger.prune_cursor(key), ledger.prune_cursor_count()),
        (None, 0)
    );
}

#[test]
fn a_prune_cursor_goes_with_the_last_slot_a_sweep_or_a_prune_drops() {
    let mut ledger = LocalLedger::default();
    let demand = [slot_demand("per-client", 1)];
    let key = quota_key_hash("per-client", "acme");
    let call = CallId::generate();
    reserve(&mut ledger, &demand, call, at(1_000 * SECOND)).unwrap();
    ledger.settle(call);
    ledger.set_prune_cursor(key, call);

    ledger.drop_slots(key, &[call]);

    assert_eq!(ledger.prune_cursor_count(), 0);
}

#[tokio::test]
async fn an_admission_that_finds_the_holders_of_its_key_ended_leaves_no_cursor_behind() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let Ok(Admission::Admitted { call_id, .. }) = admit(&node, &quotas).await else {
        panic!("the first call is admitted");
    };
    let refused = admit(&node, &quotas).await;
    assert_eq!(
        throttle_of(&refused),
        Some(throttled("per-client", Duration::ZERO))
    );
    assert_eq!(node.quotas.state().ledger.prune_cursor_count(), 1);
    node.backend.lose_record(call_id);

    let next = admit(&node, &quotas).await;

    assert!(admitted(&next), "{next:?}");
    assert_eq!(node.quotas.state().ledger.prune_cursor_count(), 0);
}

fn an_idempotent_call(node: &Node, key: &str) -> NewCall {
    let mut call = a_call(node);
    key.clone_into(&mut call.record.idempotency_key);
    call.dedup = Some(DedupSpec::of(&call.record.scope, key, [7; 32]));
    call
}

async fn admit_call(
    node: &Node,
    quotas: &[AppliedQuota],
    call: NewCall,
) -> Result<Admission, LocalAdmitError> {
    node.quotas
        .admit(&node.backend, &node.clock, quotas, call)
        .await
}

fn admits_sent(node: &Node) -> usize {
    node.backend
        .take_calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::Admit(_)))
        .count()
}

#[tokio::test]
async fn a_duplicate_of_a_running_call_is_attached_with_the_share_full_and_takes_no_slot() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let Ok(Admission::Admitted { call_id: first, .. }) =
        admit_call(&node, &quotas, an_idempotent_call(&node, "order-42")).await
    else {
        panic!("the first call is admitted");
    };
    node.backend.take_calls();
    node.backend
        .script_admits([AdmitReply::Answer(Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::InFlight,
            made: Made::New,
        })]);

    let duplicate = an_idempotent_call(&node, "order-42");
    let duplicate_id = duplicate.call_id;
    let answer = admit_call(&node, &quotas, duplicate).await;

    assert!(
        matches!(
            answer,
            Ok(Admission::Attached { call_id, record_state: DedupRecordState::InFlight, .. }) if call_id == first
        ),
        "{answer:?}"
    );
    let calls = node.backend.take_calls();
    assert!(
        calls.iter().any(|call| matches!(
            call,
            FakeCall::DedupRecord { op, scope, key }
                if op.to_string() == "acme.orders.v1.Orders/Create" && scope == "tenant:acme" && key == "order-42"
        )),
        "the node asks for the record of the key: {calls:?}"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| matches!(call, FakeCall::Admit(sent) if sent.call_id == duplicate_id))
            .count(),
        1,
        "the duplicate reaches the Backend once"
    );
    let another = admit(&node, &quotas).await;
    assert_eq!(
        throttle_of(&another),
        Some(throttled("per-client", Duration::ZERO)),
        "the running call still holds the only slot, and the duplicate took none"
    );
}

#[tokio::test]
async fn a_duplicate_with_another_request_is_in_conflict_with_the_share_full() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let Ok(Admission::Admitted { call_id: first, .. }) =
        admit_call(&node, &quotas, an_idempotent_call(&node, "order-42")).await
    else {
        panic!("the first call is admitted");
    };
    node.backend
        .script_admits([AdmitReply::Answer(Admission::Conflict {
            call_id: first,
            made: Made::New,
        })]);

    let answer = admit_call(&node, &quotas, an_idempotent_call(&node, "order-42")).await;

    assert!(
        matches!(answer, Ok(Admission::Conflict { call_id, .. }) if call_id == first),
        "{answer:?}"
    );
}

#[tokio::test]
async fn a_new_call_is_throttled_by_a_full_share_without_the_backend_when_its_key_names_no_record()
{
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    admit_call(&node, &quotas, an_idempotent_call(&node, "order-42"))
        .await
        .unwrap();
    node.backend.take_calls();

    let answer = admit_call(&node, &quotas, an_idempotent_call(&node, "order-43")).await;

    assert_eq!(
        throttle_of(&answer),
        Some(throttled("per-client", Duration::ZERO))
    );
    assert_eq!(
        admits_sent(&node),
        0,
        "the Backend is never asked to admit it"
    );
}

#[tokio::test]
async fn a_call_without_a_key_is_throttled_by_a_full_share_and_no_record_is_read() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    admit_call(&node, &quotas, an_idempotent_call(&node, "order-42"))
        .await
        .unwrap();
    node.backend.take_calls();

    let answer = admit(&node, &quotas).await;

    assert_eq!(
        throttle_of(&answer),
        Some(throttled("per-client", Duration::ZERO))
    );
    let calls = node.backend.take_calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, FakeCall::DedupRecord { .. } | FakeCall::Admit(_))),
        "{calls:?}"
    );
}

#[tokio::test]
async fn a_duplicate_is_throttled_by_the_rate_that_is_spent_though_the_share_is_full() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [
        local_rate("per-tenant", "acme", 10.0, 1),
        local_slots("per-client", "orders-app", 1),
    ];
    admit_call(&node, &quotas, an_idempotent_call(&node, "order-42"))
        .await
        .unwrap();
    node.backend.take_calls();

    let answer = admit_call(&node, &quotas, an_idempotent_call(&node, "order-42")).await;

    assert_eq!(
        throttle_of(&answer),
        Some(throttled("per-tenant", Duration::from_millis(100)))
    );
    let calls = node.backend.take_calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, FakeCall::DedupRecord { .. } | FakeCall::Admit(_))),
        "a call a rate refused costs no round trip: {calls:?}"
    );
}

#[tokio::test]
async fn a_duplicate_a_rate_refuses_reads_no_record_though_the_share_has_room() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [
        local_rate("per-tenant", "acme", 10.0, 1),
        local_slots("per-client", "orders-app", 5),
    ];
    admit_call(&node, &quotas, an_idempotent_call(&node, "order-42"))
        .await
        .unwrap();
    node.backend.take_calls();

    let answer = admit_call(&node, &quotas, an_idempotent_call(&node, "order-42")).await;

    assert_eq!(
        throttle_of(&answer),
        Some(throttled("per-tenant", Duration::from_millis(100)))
    );
    let calls = node.backend.take_calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, FakeCall::DedupRecord { .. } | FakeCall::Admit(_))),
        "{calls:?}"
    );
}

#[tokio::test]
async fn a_call_whose_record_cannot_be_read_is_throttled_by_a_full_share() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    admit_call(&node, &quotas, an_idempotent_call(&node, "order-42"))
        .await
        .unwrap();
    node.backend.take_calls();
    node.backend.fail(FailingMethod::DedupRecord, 1);

    let answer = admit_call(&node, &quotas, an_idempotent_call(&node, "order-42")).await;

    assert_eq!(
        throttle_of(&answer),
        Some(throttled("per-client", Duration::ZERO))
    );
    assert_eq!(admits_sent(&node), 0);
}

#[tokio::test]
async fn a_duplicate_spends_its_rate_when_the_share_is_full() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [
        local_rate("per-tenant", "acme", 10.0, 2),
        local_slots("per-client", "orders-app", 1),
    ];
    let Ok(Admission::Admitted { call_id: first, .. }) =
        admit_call(&node, &quotas, an_idempotent_call(&node, "order-42")).await
    else {
        panic!("the first call is admitted");
    };
    node.backend
        .script_admits([AdmitReply::Answer(Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::InFlight,
            made: Made::New,
        })]);
    admit_call(&node, &quotas, an_idempotent_call(&node, "order-42"))
        .await
        .unwrap();

    let third = admit_call(&node, &quotas, an_idempotent_call(&node, "order-42")).await;

    assert_eq!(
        throttle_of(&third),
        Some(throttled("per-tenant", Duration::from_millis(100))),
        "the first call and the attach spent the burst of two"
    );
}

async fn let_through(node: &Node, quotas: &[AppliedQuota], key: &str) -> CallId {
    match admit_call(node, quotas, an_idempotent_call(node, key)).await {
        Ok(Admission::Admitted { call_id, .. }) => call_id,
        other => panic!("the duplicate is admitted as its record was released: {other:?}"),
    }
}

async fn end_call(node: &Node, call_id: CallId) {
    let mut record = node.backend.call(&call_id).await.unwrap().unwrap();
    record.state = CallState::Completed;
    node.backend.set_record(call_id, record);
}

fn sorted(mut calls: Vec<CallId>) -> Vec<CallId> {
    calls.sort_unstable();
    calls
}

#[tokio::test]
async fn a_call_let_through_a_full_share_and_admitted_holds_a_slot_and_the_next_new_call_is_throttled()
 {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let first = let_through(&node, &quotas, "order-42").await;
    node.backend.take_calls();

    let second = let_through(&node, &quotas, "order-42").await;

    assert_eq!(
        node.quotas.state().ledger.holders(quotas[0].key_hash()),
        sorted(vec![first, second]),
        "the call took a slot though the share was full"
    );
    let another = admit(&node, &quotas).await;
    assert_eq!(
        throttle_of(&another),
        Some(throttled("per-client", Duration::ZERO))
    );
}

#[tokio::test]
async fn the_slot_of_a_call_let_through_a_full_share_is_given_back_when_the_call_ends() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let first = let_through(&node, &quotas, "order-42").await;
    let second = let_through(&node, &quotas, "order-42").await;

    end_call(&node, first).await;
    let while_one_runs = admit(&node, &quotas).await;
    end_call(&node, second).await;
    let after_both_ended = admit(&node, &quotas).await;

    assert_eq!(
        throttle_of(&while_one_runs),
        Some(throttled("per-client", Duration::ZERO)),
        "the call let through still runs"
    );
    assert!(admitted(&after_both_ended), "{after_both_ended:?}");
}

#[tokio::test]
async fn a_round_of_cancelling_and_resending_never_raises_the_running_calls_past_the_share_plus_one()
 {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let key = quotas[0].key_hash();
    let first = let_through(&node, &quotas, "order-42").await;
    let second = let_through(&node, &quotas, "order-42").await;

    end_call(&node, first).await;
    let third = let_through(&node, &quotas, "order-42").await;
    end_call(&node, second).await;
    let fourth = let_through(&node, &quotas, "order-42").await;

    assert_eq!(
        node.quotas.state().ledger.holders(key),
        sorted(vec![third, fourth])
    );
    let another = admit(&node, &quotas).await;
    assert_eq!(
        throttle_of(&another),
        Some(throttled("per-client", Duration::ZERO))
    );
}

#[tokio::test]
async fn a_call_let_through_a_full_share_holds_a_slot_of_every_slot_quota_it_names() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [
        local_slots("per-client", "orders-app", 1),
        local_slots("per-tenant", "acme", 5),
    ];
    let first = let_through(&node, &quotas, "order-42").await;

    let second = let_through(&node, &quotas, "order-42").await;

    let state = node.quotas.state();
    let ledger = &state.ledger;
    assert_eq!(
        ledger.holders(quotas[0].key_hash()),
        sorted(vec![first, second])
    );
    assert_eq!(
        ledger.holders(quotas[1].key_hash()),
        sorted(vec![first, second])
    );
}

const PAST_THE_CALL_DEADLINE: Duration = Duration::from_secs(60);

#[tokio::test]
async fn a_call_let_through_a_full_share_whose_answer_was_lost_holds_its_slot_until_it_is_known_ended()
 {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let key = quotas[0].key_hash();
    let first = let_through(&node, &quotas, "order-42").await;
    node.backend
        .script_admits([AdmitReply::Ambiguous { executed: true }]);
    let resent = an_idempotent_call(&node, "order-42");
    let lost = resent.call_id;

    let answer = admit_call(&node, &quotas, resent).await;
    let next = admit(&node, &quotas).await;

    assert!(
        matches!(
            answer,
            Err(LocalAdmitError::Backend(BackendError::Ambiguous { .. }))
        ),
        "{answer:?}"
    );
    assert_eq!(
        node.quotas.state().ledger.holders(key),
        sorted(vec![first, lost]),
        "the call whose answer was lost took a slot though the share was full"
    );
    assert_eq!(
        throttle_of(&next),
        Some(throttled("per-client", Duration::ZERO))
    );

    end_call(&node, first).await;
    node.local.advance(PAST_THE_CALL_DEADLINE).unwrap();
    let while_it_may_run = admit(&node, &quotas).await;
    end_call(&node, lost).await;
    let once_it_ended = admit(&node, &quotas).await;

    assert_eq!(
        throttle_of(&while_it_may_run),
        Some(throttled("per-client", Duration::ZERO)),
        "the call whose answer was lost may still run"
    );
    assert!(admitted(&once_it_ended), "{once_it_ended:?}");
}

#[tokio::test]
async fn a_call_let_through_a_full_share_whose_answer_was_lost_and_was_never_admitted_gives_its_slot_back()
 {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let key = quotas[0].key_hash();
    let first = let_through(&node, &quotas, "order-42").await;
    node.backend
        .script_admits([AdmitReply::Ambiguous { executed: false }]);
    let resent = an_idempotent_call(&node, "order-42");
    let lost = resent.call_id;

    let answer = admit_call(&node, &quotas, resent).await;
    let next = admit(&node, &quotas).await;

    assert!(answer.is_err(), "{answer:?}");
    assert_eq!(
        node.quotas.state().ledger.holders(key),
        sorted(vec![first, lost]),
        "the node cannot tell the call was never admitted"
    );
    assert_eq!(
        throttle_of(&next),
        Some(throttled("per-client", Duration::ZERO))
    );

    end_call(&node, first).await;
    node.local.advance(PAST_THE_CALL_DEADLINE).unwrap();
    let after = admit(&node, &quotas).await;

    assert!(admitted(&after), "{after:?}");
}

#[tokio::test]
async fn a_call_let_through_a_full_share_that_is_not_admitted_holds_no_slot() {
    let node = node_of_a_cluster_of(1).await;
    let quotas = [local_slots("per-client", "orders-app", 1)];
    let first = let_through(&node, &quotas, "order-42").await;
    node.backend.script_admits([AdmitReply::NotExecuted]);

    let answer = admit_call(&node, &quotas, an_idempotent_call(&node, "order-42")).await;

    assert!(answer.is_err(), "{answer:?}");
    assert_eq!(
        node.quotas.state().ledger.holders(quotas[0].key_hash()),
        vec![first]
    );
}

const BEYOND_A_LATE_READING: i64 = 10 * SECOND + 1;

#[test]
fn a_reading_that_comes_back_after_a_jump_ahead_is_decided_at_the_latest_and_refills_nothing_until_readings_pass_it()
 {
    let demand = [rate_demand("limited", 1.0, 10)];
    let mut ledger = LocalLedger::default();
    let drained: Vec<_> = (0..10)
        .map(|_| reserve(&mut ledger, &demand, CallId::generate(), at(100 * SECOND)))
        .collect();
    assert_eq!(drained, vec![Ok(()); 10], "the burst is let in");

    let back = reserve(
        &mut ledger,
        &demand,
        CallId::generate(),
        at(100 * SECOND - 20 * SECOND),
    );
    let half_a_second_on = reserve(
        &mut ledger,
        &demand,
        CallId::generate(),
        at(100 * SECOND + SECOND / 2),
    );
    let a_second_on = reserve(&mut ledger, &demand, CallId::generate(), at(101 * SECOND));

    assert_eq!(
        back,
        Err(refusal("limited", Duration::from_secs(1))),
        "a reading twenty seconds behind is decided at the latest: the lag refills nothing"
    );
    assert_eq!(
        half_a_second_on,
        Err(refusal("limited", Duration::from_millis(500))),
        "half a second of the node's own time refills half an interval, not the lag"
    );
    assert_eq!(
        a_second_on,
        Ok(()),
        "a whole interval of the node's own time refills one"
    );
}

#[test]
fn a_node_whose_time_oscillates_across_a_jump_admits_no_more_than_one_clock_would() {
    let demand = [rate_demand("limited", 1.0, 1)];
    let jumped = 100 * SECOND + 3_600 * SECOND;
    let mut ledger = LocalLedger::default();
    reserve(&mut ledger, &demand, CallId::generate(), at(jumped)).unwrap();

    let readings: Vec<_> = (0..10)
        .map(|round| {
            let behind = at(100 * SECOND + round * 30 * SECOND);
            reserve(&mut ledger, &demand, CallId::generate(), behind)
        })
        .collect();
    let past_the_jump = reserve(
        &mut ledger,
        &demand,
        CallId::generate(),
        at(jumped + SECOND),
    );

    assert_eq!(
        readings,
        vec![Err(refusal("limited", Duration::from_secs(1))); 10],
        "readings behind the jump refill nothing, however often they come back and forth"
    );
    assert_eq!(
        past_the_jump,
        Ok(()),
        "one interval after the jump refills one"
    );
}

#[test]
fn a_reading_more_than_a_late_reading_behind_the_latest_is_warned_of_once_per_episode() {
    let (logs, _guard) = crate::test_support::logging();
    let demand = [rate_demand("limited", 1.0, 1)];
    let latest = 1_000 * SECOND;
    let mut ledger = LocalLedger::default();
    reserve(&mut ledger, &demand, CallId::generate(), at(latest)).unwrap();
    let warnings = |logs: &crate::test_support::Logs| logs.lines_with("behind the latest").len();

    let _exactly = reserve(
        &mut ledger,
        &demand,
        CallId::generate(),
        at(latest - 10 * SECOND),
    );
    let after_exactly = warnings(&logs);
    let _beyond = reserve(
        &mut ledger,
        &demand,
        CallId::generate(),
        at(latest - BEYOND_A_LATE_READING),
    );
    let _further = reserve(
        &mut ledger,
        &demand,
        CallId::generate(),
        at(latest - 2 * BEYOND_A_LATE_READING),
    );
    let first_episode = warnings(&logs);
    let _caught_up = reserve(
        &mut ledger,
        &demand,
        CallId::generate(),
        at(latest + 2 * SECOND),
    );
    let _again = reserve(
        &mut ledger,
        &demand,
        CallId::generate(),
        at(latest - BEYOND_A_LATE_READING),
    );

    assert_eq!(
        (after_exactly, first_episode, warnings(&logs)),
        (0, 1, 2),
        "no warning at exactly the late reading, one for an episode however many readings it holds, and one for the next"
    );
}
