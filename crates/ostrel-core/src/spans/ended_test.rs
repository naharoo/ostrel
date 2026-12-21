use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::CallRecord;
use ostrel_backend::types::{
    AttemptMove, AttemptPhase, AttemptResult, CallMove, CallState, LedTo, Made, Moved, Next, SpanId,
};
use ostrel_backend::{Backend as _, Clock as _};
use ostrel_crypto::Purpose;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Executed, Outcome, OutcomeCode, TraceContext,
};
use ostrel_proto::ostrel::internal::v1::{
    TraceUserAttribute, TraceUserAttributes, trace_user_attribute,
};

use super::*;
use crate::cancellation::{CancelReason, CancelResult};
use crate::operator_cancel::OperatorCancels;
use crate::payload_seal::{LateSeal, Place};
use crate::spans::{ClientName, PendingEnds, RecordingSpans, SpanStatus, TenantName};
use crate::test_seal::{SealRig, seal_rig};
use crate::test_support::{
    CALL_TRACE_ID, CALLING_CLIENT, CREATE, CallFixture, CallSettings, group, op,
};
use crate::trace_context::TraceId;

const CALLER_SPAN: &str = "00f067aa0ba902b7";

const ROOM: usize = 8;

fn emitting(spans: &RecordingSpans, detail: SpanDetail) -> EndedSpans {
    EndedSpans::new(Arc::new(spans.clone()), detail, PendingEnds::new(ROOM))
}

fn trace_id() -> TraceId {
    TraceId::from_traceparent(&format!("00-{CALL_TRACE_ID}-{CALLER_SPAN}-01")).unwrap()
}

fn caller_span() -> SpanId {
    SpanId::try_from([0x00, 0xf0, 0x67, 0xaa, 0x0b, 0xa9, 0x02, 0xb7]).unwrap()
}

/// What the Backend's answer says about the end of the fixture's call: the record is the fake's and the move is
/// built as the real adapters build it, which the fake does not.
fn moved_by(
    fixture: &CallFixture,
    made: Made,
    outcome: &Outcome,
    left: (CallState, Option<AttemptPhase>),
    entered: (CallState, Option<AttemptPhase>),
) -> Moved {
    Moved {
        made,
        call: CallMove {
            sampled: true,
            trace_id: Some(String::from("0af7651916cd43dd8448eb211c80319c")),
            op: op(CREATE),
            exchange_pattern: ExchangePattern::RequestResponse,
            admitted_at: Ts::UNIX_EPOCH,
            left: left.0,
            entered: entered.0,
            outcome: (entered.0 == CallState::Completed).then(|| outcome.clone()),
            led_to: LedTo::Nothing,
        },
        attempts: left
            .1
            .zip(entered.1)
            .map(|(left, entered)| AttemptMove {
                attempt: fixture.attempt.clone(),
                op: op(CREATE),
                group: group(),
                left,
                entered,
                outcome: (entered == AttemptPhase::Ended).then(|| outcome.clone()),
            })
            .into_iter()
            .collect(),
    }
}

/// The handler of the fixture's attempt answers `done`: the attempt and the call end.
async fn finish_ok(fixture: &CallFixture) -> Moved {
    fixture
        .backend
        .complete(
            &fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .expect("the handler answers");
    let outcome = fixture.record().await.outcome.expect("the call ended");
    moved_by(
        fixture,
        Made::New,
        &outcome,
        (CallState::Running, Some(AttemptPhase::Running)),
        (CallState::Completed, Some(AttemptPhase::Ended)),
    )
}

async fn after(ended: &EndedSpans, fixture: &CallFixture, moved: &Moved) {
    let Some(_room) = ended.start(moved) else {
        return;
    };
    let record = fixture.record().await;
    ended.describe(&fixture.call_id, &record, moved, Ok(fixture.clock.now()));
}

#[tokio::test]
async fn a_call_that_ends_ok_has_an_attempt_span_under_its_call_span_under_the_callers_span() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let spans = RecordingSpans::default();
    let moved = finish_ok(&fixture).await;
    fixture
        .clock
        .advance(Duration::from_secs(2))
        .expect("the test clock stays in range");

    after(&emitting(&spans, SpanDetail::default()), &fixture, &moved).await;

    let record = fixture.record().await;
    let attempt = &record.branches[0].attempts[0];
    let call_attributes = vec![
        SpanAttribute::RpcSystem,
        SpanAttribute::Op(op(CREATE)),
        SpanAttribute::CallId(fixture.call_id),
        SpanAttribute::ExchangePattern(ExchangePattern::RequestResponse),
        SpanAttribute::Outcome(OutcomeCode::Ok),
        SpanAttribute::Executed(Executed::Yes),
        SpanAttribute::ClientId(ClientName::new(CALLING_CLIENT)),
    ];
    let mut attempt_attributes = call_attributes.clone();
    attempt_attributes.splice(
        3..3,
        [SpanAttribute::Attempt(1), SpanAttribute::Group(group())],
    );
    assert_eq!(
        spans.taken(),
        vec![
            FinishedSpan {
                trace_id: trace_id(),
                span_id: attempt.span_id,
                parent_span_id: Some(record.span_id),
                trace_flags: 1,
                trace_state: String::new(),
                name: format!("ostrel.attempt {CREATE}"),
                kind: SpanKind::Producer,
                start: attempt.claimed_at,
                end: attempt.ended_at.expect("the attempt ended"),
                attributes: attempt_attributes,
                events: Vec::new(),
                links: Vec::new(),
                status: SpanStatus::Unset,
            },
            FinishedSpan {
                trace_id: trace_id(),
                span_id: record.span_id,
                parent_span_id: Some(caller_span()),
                trace_flags: 1,
                trace_state: String::new(),
                name: format!("ostrel.call {CREATE}"),
                kind: SpanKind::Internal,
                start: record.admitted_at,
                end: fixture.clock.now(),
                attributes: call_attributes,
                events: Vec::new(),
                links: Vec::new(),
                status: SpanStatus::Unset,
            },
        ]
    );
}

#[tokio::test]
async fn a_replay_of_the_end_describes_nothing_so_two_nodes_ending_a_call_make_one_call_span() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let spans = RecordingSpans::default();
    let ended = emitting(&spans, SpanDetail::default());
    let first = finish_ok(&fixture).await;
    let second = Moved {
        made: Made::Replay,
        ..first.clone()
    };

    after(&ended, &fixture, &first).await;
    after(&ended, &fixture, &second).await;

    let names: Vec<String> = spans.taken().into_iter().map(|span| span.name).collect();
    assert_eq!(
        names,
        vec![
            format!("ostrel.attempt {CREATE}"),
            format!("ostrel.call {CREATE}")
        ]
    );
}

#[tokio::test]
async fn a_cancel_that_ends_a_call_nobody_claimed_has_a_call_span_with_the_cancel_event_and_no_attempt()
 {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let spans = RecordingSpans::default();
    let reason = CancelReason::try_from("the customer left").unwrap();
    let CancelResult::Finished { outcome, .. } = OperatorCancels::new(&fixture.backend)
        .cancel(fixture.call_id, "olga", &reason)
        .await
        .expect("the cancel is made")
    else {
        panic!("the call was not claimed");
    };
    let moved = moved_by(
        &fixture,
        Made::New,
        &outcome,
        (CallState::Admitted, None),
        (CallState::Completed, None),
    );

    after(&emitting(&spans, SpanDetail::default()), &fixture, &moved).await;

    let taken = spans.taken();
    assert_eq!(taken.len(), 1, "{taken:?}");
    let call = &taken[0];
    assert_eq!(call.name, format!("ostrel.call {CREATE}"));
    assert_eq!(call.status, SpanStatus::Error);
    assert!(
        call.attributes
            .contains(&SpanAttribute::Outcome(OutcomeCode::Cancelled)),
        "{call:?}"
    );
    let requested_at = fixture
        .record()
        .await
        .cancel
        .expect("the cancel is kept")
        .requested_at;
    assert_eq!(
        call.events,
        vec![SpanEvent {
            at: requested_at,
            kind: SpanEventKind::CancelRequested {
                reason: "the customer left".to_owned()
            },
        }]
    );
}

#[tokio::test]
async fn a_cancel_that_only_asks_a_running_attempt_to_stop_describes_nothing() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let spans = RecordingSpans::default();
    let reason = CancelReason::try_from("stop").unwrap();
    let CancelResult::Stopping { .. } = OperatorCancels::new(&fixture.backend)
        .cancel(fixture.call_id, "olga", &reason)
        .await
        .expect("the cancel is made")
    else {
        panic!("the attempt keeps running");
    };
    let moved = moved_by(
        &fixture,
        Made::New,
        &Outcome::default(),
        (CallState::Running, Some(AttemptPhase::Running)),
        (CallState::Running, Some(AttemptPhase::Stopping)),
    );

    after(&emitting(&spans, SpanDetail::default()), &fixture, &moved).await;

    assert_eq!(spans.taken(), Vec::new());
}

#[tokio::test]
async fn a_call_whose_end_the_node_cannot_date_has_its_attempt_span_and_no_call_span() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let record = fixture.record().await;

    let spans = ended_spans(
        fixture.call_id,
        &record,
        &moved,
        None,
        &SpanDetail::default(),
    );

    let names: Vec<String> = spans.into_iter().map(|span| span.name).collect();
    assert_eq!(names, vec![format!("ostrel.attempt {CREATE}")]);
}

#[tokio::test]
async fn a_call_of_no_tenant_has_no_tenant_attribute_even_where_the_config_includes_it() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let mut record = fixture.record().await;
    record.init.tenant = String::new();

    let spans = ended_spans(
        fixture.call_id,
        &record,
        &moved,
        Some(fixture.clock.now()),
        &SpanDetail {
            include_tenant: true,
            user_attributes: Vec::new(),
        },
    );

    assert_eq!(spans.len(), 2, "the call span and the attempt span");
    for span in &spans {
        assert!(
            span.attributes
                .iter()
                .all(|attribute| !matches!(attribute, SpanAttribute::Tenant(_))),
            "{span:?}"
        );
    }
}

#[tokio::test]
async fn the_tenant_is_on_a_span_only_where_the_config_includes_it_and_the_deadline_has_its_event()
{
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let mut record = fixture.record().await;
    record.outcome = Some(Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        executed: Executed::Unknown.into(),
        ..Outcome::default()
    });
    record.init.tenant = "acme".to_owned();
    let now = Some(fixture.clock.now());

    let without = ended_spans(
        fixture.call_id,
        &record,
        &moved,
        now,
        &SpanDetail::default(),
    );
    let with = ended_spans(
        fixture.call_id,
        &record,
        &moved,
        now,
        &SpanDetail {
            include_tenant: true,
            user_attributes: Vec::new(),
        },
    );

    let tenant = SpanAttribute::Tenant(TenantName::new("acme"));
    assert!(
        without
            .iter()
            .all(|span| !span.attributes.contains(&tenant))
    );
    assert!(with.iter().all(|span| span.attributes.contains(&tenant)));
    assert_eq!(
        with[1].events,
        vec![SpanEvent {
            at: record.deadline,
            kind: SpanEventKind::DeadlineReached,
        }]
    );
}

#[tokio::test]
async fn the_flags_and_state_of_the_callers_trace_are_carried_and_an_unsampled_call_is_still_described()
 {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let mut record = fixture.record().await;
    record.init.trace = Some(TraceContext {
        traceparent: format!("00-{CALL_TRACE_ID}-{CALLER_SPAN}-00"),
        tracestate: "vendor=1".to_owned(),
        ..TraceContext::default()
    });

    let spans = ended_spans(
        fixture.call_id,
        &record,
        &moved,
        Some(fixture.clock.now()),
        &SpanDetail::default(),
    );

    assert_eq!(spans.len(), 2);
    for span in &spans {
        assert_eq!(
            (span.trace_flags, span.trace_state.as_str()),
            (0, "vendor=1")
        );
    }
}

#[tokio::test]
async fn a_call_without_a_usable_trace_is_not_described() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let mut record = fixture.record().await;
    for traceparent in ["", "garbage"] {
        record.init.trace = Some(TraceContext {
            traceparent: traceparent.to_owned(),
            ..TraceContext::default()
        });

        let spans = ended_spans(
            fixture.call_id,
            &record,
            &moved,
            Some(fixture.clock.now()),
            &SpanDetail::default(),
        );

        assert_eq!(spans, Vec::new(), "{traceparent:?}");
    }
}

#[tokio::test]
async fn no_payload_token_metadata_or_error_text_reaches_a_span() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let mut record = fixture.record().await;
    record.init.request = b"PLANTED-PAYLOAD".to_vec();
    record.init.metadata = b"PLANTED-METADATA".to_vec();
    record.outcome = Some(Outcome {
        code: OutcomeCode::ResponderFailed.into(),
        detail: "PLANTED-DETAIL".to_owned(),
        detail_code: "PLANTED-CODE".to_owned(),
        ..Outcome::default()
    });

    let spans = ended_spans(
        fixture.call_id,
        &record,
        &moved,
        Some(fixture.clock.now()),
        &SpanDetail::default(),
    );

    let shown = format!("{spans:?}");
    assert!(!shown.contains("PLANTED"), "{shown}");
    assert_eq!(spans.len(), 2);
}

#[tokio::test]
async fn an_end_is_described_only_while_fewer_than_the_limit_are_being_described() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let spans = RecordingSpans::default();
    let ended = EndedSpans::new(
        Arc::new(spans.clone()),
        SpanDetail::default(),
        PendingEnds::new(1),
    );
    let moved = finish_ok(&fixture).await;

    let first = ended.start(&moved);
    let second = ended.start(&moved);

    assert!(first.is_some(), "the first end has room");
    assert!(second.is_none(), "the second end finds the room taken");
    assert_eq!(spans.lost(), 1, "the end that found no room was counted");
    drop(first);
    assert!(
        ended.start(&moved).is_some(),
        "a description that finished gives its room back"
    );
    assert_eq!(spans.lost(), 1);
}

#[tokio::test]
async fn a_move_that_ends_nothing_and_a_replay_take_no_room_and_lose_nothing() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let spans = RecordingSpans::default();
    let ended = EndedSpans::new(
        Arc::new(spans.clone()),
        SpanDetail::default(),
        PendingEnds::new(1),
    );
    let first = finish_ok(&fixture).await;
    let replay = Moved {
        made: Made::Replay,
        ..first.clone()
    };
    let stopping = moved_by(
        &fixture,
        Made::New,
        &Outcome::default(),
        (CallState::Running, Some(AttemptPhase::Running)),
        (CallState::Running, Some(AttemptPhase::Stopping)),
    );

    assert!(ended.start(&replay).is_none());
    assert!(ended.start(&stopping).is_none());

    assert_eq!(spans.lost(), 0);
    assert!(ended.start(&first).is_some(), "no room was taken");
}

#[tokio::test]
async fn an_end_of_a_call_whose_trace_is_not_sampled_takes_no_room_and_loses_nothing() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let spans = RecordingSpans::default();
    let ended = EndedSpans::new(
        Arc::new(spans.clone()),
        SpanDetail::default(),
        PendingEnds::new(1),
    );
    let sampled = finish_ok(&fixture).await;
    let unsampled = Moved {
        call: CallMove {
            sampled: false,
            trace_id: None,
            ..sampled.call.clone()
        },
        ..sampled.clone()
    };

    assert!(ended.start(&unsampled).is_none());

    assert_eq!(spans.lost(), 0, "an unsampled end is not a lost one");
    assert!(ended.start(&sampled).is_some(), "no room was taken");
}

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

#[tokio::test]
async fn the_events_of_a_call_span_are_in_the_order_they_happened_and_a_redelivery_is_dated_by_its_attempts_end()
 {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let mut record = fixture.record().await;
    let attempt = record.branches[0].attempts[0].clone();
    record.cancel = Some(ostrel_backend::types::CancelMark {
        requested_at: ts(5_000_000),
        reason: "the customer left".to_owned(),
        by: "olga".to_owned(),
    });
    record.branches[0].attempts = vec![
        ostrel_backend::types::AttemptRecord {
            redelivered: true,
            ended_at: Some(ts(9_000_000)),
            ..attempt.clone()
        },
        ostrel_backend::types::AttemptRecord {
            redelivered: true,
            ended_at: Some(ts(3_000_000)),
            ..attempt.clone()
        },
        ostrel_backend::types::AttemptRecord {
            redelivered: true,
            ended_at: None,
            ..attempt.clone()
        },
        ostrel_backend::types::AttemptRecord {
            redelivered: false,
            ended_at: Some(ts(4_000_000)),
            ..attempt
        },
    ];

    let events = call_events(&record, &Outcome::default());

    assert_eq!(
        events,
        vec![
            SpanEvent {
                at: ts(3_000_000),
                kind: SpanEventKind::Redelivered,
            },
            SpanEvent {
                at: ts(5_000_000),
                kind: SpanEventKind::CancelRequested {
                    reason: "the customer left".to_owned(),
                },
            },
            SpanEvent {
                at: ts(9_000_000),
                kind: SpanEventKind::Redelivered,
            },
        ]
    );
}

#[tokio::test]
async fn a_retry_scheduled_names_its_delay_from_the_time_it_was_scheduled_to_the_time_it_is_due() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let mut record = fixture.record().await;
    record.branches[0].scheduled_retries = vec![
        ostrel_backend::types::ScheduledRetry {
            attempt: 2.try_into().unwrap(),
            scheduled_at: ts(2_000_000),
            due_at: ts(2_500_000),
        },
        ostrel_backend::types::ScheduledRetry {
            attempt: 3.try_into().unwrap(),
            scheduled_at: ts(1_000_000),
            due_at: ts(1_000_000),
        },
    ];

    let events = call_events(&record, &Outcome::default());

    assert_eq!(
        events,
        vec![
            SpanEvent {
                at: ts(1_000_000),
                kind: SpanEventKind::RetryScheduled {
                    delay: Duration::ZERO
                },
            },
            SpanEvent {
                at: ts(2_000_000),
                kind: SpanEventKind::RetryScheduled {
                    delay: Duration::from_millis(500)
                },
            },
        ]
    );
}

fn subject_attributes() -> TraceUserAttributes {
    TraceUserAttributes {
        entries: vec![TraceUserAttribute {
            name: "subject".to_owned(),
            value: Some(trace_user_attribute::Value::Text("s-1".to_owned())),
        }],
    }
}

fn listing_the_subject() -> SpanDetail {
    SpanDetail {
        include_tenant: false,
        user_attributes: vec!["subject".to_owned()],
    }
}

/// The record of the fixture's call as admission with encryption stores it: the attributes sealed, none in the
/// clear.
async fn sealed_record(fixture: &CallFixture, rig: &SealRig) -> CallRecord {
    let mut record = fixture.record().await;
    let place = Place {
        call_id: &record.init.call_id,
        op_id: &record.init.op_id,
        tenant: &record.init.tenant,
        purpose: Purpose::UserAttributes,
        seq: 0,
    };
    let sealed = rig
        .seal
        .seal(
            true,
            &place,
            Bytes::from(subject_attributes().encode_to_vec()),
        )
        .await
        .expect("the attributes seal");
    record.init.sealed_trace_user_attributes = sealed.to_vec();
    record.init.trace_user_attributes = None;
    if let Some(policy) = record.init.policy.as_mut() {
        policy.encrypt_payloads = true;
    }
    record
}

fn shown_on_the_call_span(
    record: &CallRecord,
    moved: &Moved,
    call_id: CallId,
    at: Ts,
) -> Vec<SpanAttribute> {
    let spans = ended_spans(call_id, record, moved, Some(at), &listing_the_subject());
    spans
        .iter()
        .flat_map(|span| span.attributes.iter().cloned())
        .filter(|attribute| matches!(attribute, SpanAttribute::User(_)))
        .collect()
}

#[tokio::test]
async fn a_sealed_user_attribute_is_opened_for_the_span_that_shows_it() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let rig = seal_rig();
    let record = sealed_record(&fixture, &rig).await;
    let late = LateSeal::default();
    late.set(Arc::clone(&rig.seal));
    let ended = emitting(&RecordingSpans::default(), listing_the_subject()).opening_by(late);

    let opened = ended.opened(record).await;

    let shown = shown_on_the_call_span(&opened, &moved, fixture.call_id, fixture.clock.now());
    let expected =
        crate::spans::shown_user_attributes(Some(&subject_attributes()), &["subject".to_owned()]);
    assert_eq!(shown.len(), 2, "the call span and the attempt span show it");
    assert_eq!(shown[0], expected[0]);
}

#[tokio::test]
async fn a_sealed_user_attribute_no_key_here_opens_is_shown_on_no_span() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let record = sealed_record(&fixture, &seal_rig()).await;
    let late = LateSeal::default();
    late.set(seal_rig().seal);
    let ended = emitting(&RecordingSpans::default(), listing_the_subject()).opening_by(late);

    let opened = ended.opened(record).await;

    assert_eq!(opened.init.trace_user_attributes, None);
    assert_eq!(
        shown_on_the_call_span(&opened, &moved, fixture.call_id, fixture.clock.now()),
        Vec::new()
    );
}

#[tokio::test]
async fn a_sealed_user_attribute_is_shown_on_no_span_before_the_node_has_its_seal() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let record = sealed_record(&fixture, &seal_rig()).await;
    let ended =
        emitting(&RecordingSpans::default(), listing_the_subject()).opening_by(LateSeal::default());

    let opened = ended.opened(record).await;

    assert_eq!(
        shown_on_the_call_span(&opened, &moved, fixture.call_id, fixture.clock.now()),
        Vec::new()
    );
}

#[tokio::test]
async fn a_user_attribute_kept_in_the_clear_is_shown_as_it_was() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let moved = finish_ok(&fixture).await;
    let mut record = fixture.record().await;
    record.init.trace_user_attributes = Some(subject_attributes());
    let ended =
        emitting(&RecordingSpans::default(), listing_the_subject()).opening_by(LateSeal::default());

    let opened = ended.opened(record.clone()).await;

    assert_eq!(opened, record);
    assert_eq!(
        shown_on_the_call_span(&opened, &moved, fixture.call_id, fixture.clock.now()).len(),
        2
    );
}
