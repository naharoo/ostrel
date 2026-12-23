use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use std::time::Duration;

use ostrel_backend::types::GroupLimits;
use ostrel_backend::types::TtlError;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::Ts;

use super::*;
use crate::admission::AdmittedCall;
use crate::dispatch::DispatchPlan;
use crate::dispatch::GroupSelection;

const NOW_MICROS: i64 = 1_800_000_000_000_000;
/// The largest instant Backend time holds.
const LAST_MICROS: i64 = i64::MAX;

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).expect("the test instant is valid")
}

fn now() -> Ts {
    ts(NOW_MICROS)
}

#[test]
fn an_attachment_still_has_the_time_up_to_its_deadline() {
    let attachment = Attachment::new(CallId::generate(), ts(NOW_MICROS + 30_000_000));

    assert_eq!(
        attachment.remaining(now()),
        Some(Duration::from_secs(30)),
        "the whole timeout is left at the start"
    );
    assert_eq!(
        attachment.remaining(ts(NOW_MICROS + 29_999_999)),
        Some(Duration::from_micros(1)),
        "a microsecond before its deadline the attachment has a microsecond"
    );
}

#[test]
fn an_attachment_has_no_time_left_from_its_deadline_on() {
    let attachment = Attachment::new(CallId::generate(), ts(NOW_MICROS + 30_000_000));

    assert_eq!(
        attachment.remaining(ts(NOW_MICROS + 30_000_000)),
        None,
        "an attachment is out of time at its deadline, not after it"
    );
    assert_eq!(attachment.remaining(ts(NOW_MICROS + 30_000_001)), None);
}

#[test]
fn an_attachment_keeps_the_call_it_waits_on_and_the_deadline_it_was_given() {
    let call_id = CallId::generate();

    let attachment = Attachment::new(call_id, ts(NOW_MICROS + 1));

    assert_eq!(attachment.call_id(), call_id);
    assert_eq!(attachment.deadline(), ts(NOW_MICROS + 1));
}

#[test]
fn the_attachment_of_the_caller_a_call_was_admitted_for_has_the_calls_own_deadline() {
    let admitted = AdmittedCall {
        prefer: None,
        plan: DispatchPlan::Unicast,
        call_id: CallId::generate(),
        op: "acme.orders.v1.Orders/Create"
            .parse()
            .expect("the test op id is valid"),
        revision: 1,
        admitted_at: now(),
        deadline: ts(NOW_MICROS + 30_000_000),
        effective_timeout: Duration::from_secs(30),
        effective_wait_for_responder: Duration::ZERO,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
        group_limits: GroupLimits::default(),
        exchange_pattern: ExchangePattern::RequestResponse,
        up_window: None,
        up_judge: None,
        log_trace: None,
        tenant: String::new(),
        encrypt_payloads: false,
    };

    let attachment = Attachment::of_caller(&admitted);

    assert_eq!(
        attachment,
        Attachment::new(admitted.call_id, ts(NOW_MICROS + 30_000_000)),
        "the caller a call was admitted for waits exactly as long as the call itself"
    );
}

#[test]
fn an_attachment_that_asks_for_no_timeout_takes_the_calls_own() {
    let deadline = attachment_deadline(now(), None, Duration::from_secs(30))
        .expect("the call's own timeout is a deadline");

    assert_eq!(deadline, ts(NOW_MICROS + 30_000_000));
}

#[test]
fn an_attachment_that_asks_for_less_than_the_call_allows_keeps_its_own_timeout() {
    let deadline =
        attachment_deadline(now(), Some(Duration::from_secs(5)), Duration::from_secs(30))
            .expect("a shorter timeout is a deadline");

    assert_eq!(deadline, ts(NOW_MICROS + 5_000_000));
}

#[test]
fn an_attachment_that_asks_for_more_than_the_call_allows_is_tightened_to_it() {
    let deadline = attachment_deadline(
        now(),
        Some(Duration::from_secs(300)),
        Duration::from_secs(30),
    )
    .expect("a tightened timeout is a deadline");

    assert_eq!(
        deadline,
        ts(NOW_MICROS + 30_000_000),
        "no party waits longer than the op allows"
    );
}

#[test]
fn an_attachment_timeout_of_zero_is_refused() {
    let refused = attachment_deadline(now(), Some(Duration::ZERO), Duration::from_secs(30));

    assert_eq!(refused, Err(TtlError::Zero));
}

#[test]
fn an_attachment_timeout_that_is_not_whole_microseconds_is_refused() {
    let refused = attachment_deadline(
        now(),
        Some(Duration::from_nanos(1500)),
        Duration::from_secs(30),
    );

    assert_eq!(
        refused,
        Err(TtlError::NotWholeMicroseconds {
            ttl: Duration::from_nanos(1500)
        })
    );
}

#[test]
fn an_attachment_deadline_beyond_the_backend_time_range_is_refused() {
    let refused = attachment_deadline(
        ts(LAST_MICROS),
        Some(Duration::from_secs(1)),
        Duration::from_secs(30),
    );

    assert_eq!(
        refused,
        Err(TtlError::OutOfRange {
            from: ts(LAST_MICROS),
            ttl: Duration::from_secs(1)
        })
    );
}

#[test]
fn an_attachment_that_ran_out_of_its_own_time_reports_an_execution_it_cannot_know() {
    let call_id = CallId::generate();

    let outcome = gave_up(call_id, 2);

    assert_eq!(
        outcome,
        Outcome {
            code: OutcomeCode::DeadlineExceeded.into(),
            executed: Executed::Unknown.into(),
            call_id: call_id.to_string(),
            attempts: 2,
            ..Outcome::default()
        },
        "the call runs on after the attachment left, so whether its handler ran stays unknown, and the attempts it made are the call's"
    );
}

fn admitted_with(plan: DispatchPlan) -> AdmittedCall {
    AdmittedCall {
        prefer: None,
        plan,
        call_id: CallId::generate(),
        op: "acme.orders.v1.Orders/Create"
            .parse()
            .expect("the test op id is valid"),
        revision: 1,
        admitted_at: now(),
        deadline: ts(NOW_MICROS + 30_000_000),
        effective_timeout: Duration::from_secs(30),
        effective_wait_for_responder: Duration::ZERO,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
        group_limits: GroupLimits::default(),
        exchange_pattern: ExchangePattern::RequestResponse,
        up_window: None,
        up_judge: None,
        log_trace: None,
        tenant: String::new(),
        encrypt_payloads: false,
    }
}

#[test]
fn the_attachment_of_a_caller_knows_from_the_admission_that_its_call_is_a_broadcast() {
    let unicast = admitted_with(DispatchPlan::Unicast);
    let broadcast = admitted_with(DispatchPlan::Broadcast(
        ostrel_backend::types::CollectRule::All,
    ));

    assert_eq!(
        Attachment::of_caller(&unicast),
        Attachment::new(unicast.call_id, unicast.deadline)
    );
    assert_eq!(
        Attachment::of_caller(&broadcast),
        Attachment::of_broadcast(broadcast.call_id, broadcast.deadline)
    );
    assert_ne!(
        Attachment::new(broadcast.call_id, broadcast.deadline),
        Attachment::of_broadcast(broadcast.call_id, broadcast.deadline),
        "the kind of the call is part of what an attachment is"
    );
    assert_eq!(
        Attachment::of_broadcast(broadcast.call_id, broadcast.deadline).broadcast_known(),
        Some(true)
    );
    assert_eq!(
        Attachment::new(unicast.call_id, unicast.deadline).broadcast_known(),
        Some(false)
    );
}

#[test]
fn the_attachment_of_a_caller_that_joined_a_call_leaves_the_kind_of_the_call_to_its_own_first_read()
{
    let mut joined = admitted_with(DispatchPlan::Unicast);
    joined.attached = true;
    let mut joined_broadcast = admitted_with(DispatchPlan::Broadcast(
        ostrel_backend::types::CollectRule::All,
    ));
    joined_broadcast.attached = true;

    for admitted in [&joined, &joined_broadcast] {
        assert_eq!(
            Attachment::of_caller(admitted),
            Attachment::joined(admitted.call_id, admitted.deadline),
            "the plan of the op as it is now says nothing of the call that was joined"
        );
    }
    assert_eq!(
        Attachment::joined(joined.call_id, joined.deadline).broadcast_known(),
        None
    );
    assert_ne!(
        Attachment::joined(joined.call_id, joined.deadline),
        Attachment::new(joined.call_id, joined.deadline)
    );
    assert_ne!(
        Attachment::joined(joined.call_id, joined.deadline),
        Attachment::of_broadcast(joined.call_id, joined.deadline)
    );
}

#[test]
fn an_attachment_counts_the_reads_in_a_row_that_found_nothing_and_starts_with_none() {
    let attachment = Attachment::new(CallId::generate(), ts(NOW_MICROS + 30_000_000));

    assert_eq!(attachment.idle_reads(), 0);
    assert_eq!(attachment.clone().after_idle_reads(3).idle_reads(), 3);
    assert_eq!(
        attachment.clone().after_idle_reads(3).after_idle_reads(0),
        attachment
    );
}
