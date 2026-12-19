use std::sync::{Arc, Mutex};

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::Ts;

use super::*;
use crate::admission::AdmittedCall;
use crate::call_conversation::{Cause, Drained, Open};
use crate::call_use_cases::{CallUseCases, ItemDirection};
use crate::dispatch::{DispatchPlan, GroupSelection};
use crate::responders::BackendError;
use crate::stream_reader::Batch;
use crate::test_support::unused_calls;

#[test]
fn a_call_takes_of_its_caller_the_frames_its_pattern_names() {
    for (pattern, takes) in [
        (ExchangePattern::Unspecified, Takes::Nothing),
        (ExchangePattern::RequestResponse, Takes::Nothing),
        (ExchangePattern::RequestStream, Takes::Credits),
        (ExchangePattern::StreamRequest, Takes::Items),
        (ExchangePattern::Channel, Takes::Both),
    ] {
        assert_eq!(Takes::of(pattern), takes, "{pattern:?}");
    }
}

#[test]
fn what_a_call_takes_is_read_as_items_and_as_credits_apart() {
    for (takes, items, credits) in [
        (Takes::Nothing, false, false),
        (Takes::Credits, false, true),
        (Takes::Items, true, false),
        (Takes::Both, true, true),
    ] {
        assert_eq!(
            (takes.items(), takes.credits()),
            (items, credits),
            "{takes:?}"
        );
    }
}

#[test]
fn a_call_with_no_stream_takes_nothing() {
    assert_eq!(Takes::of_stream(None), Takes::Nothing);
}

/// What the use cases a stream calls were asked, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asked {
    Item { seq: u64, payload: Vec<u8> },
    End { seq: u64 },
    Counted(ItemDirection),
    Granted { items: u32, bytes: u64 },
    Interrupted(Option<&'static str>),
}

/// The use cases a stream calls, which record what they were asked and refuse what the test says they refuse.
#[derive(Default)]
struct Wire {
    asked: Mutex<Vec<Asked>>,
    refusing_appends: Mutex<bool>,
    refusing_grants: Mutex<bool>,
    refusing_interrupts: Mutex<bool>,
    reads: Mutex<Vec<Batch>>,
}

impl Wire {
    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    fn record(&self, asked: Asked) {
        self.asked.lock().unwrap().push(asked);
    }

    fn refuse(flag: &Mutex<bool>, refuse: bool) {
        *flag.lock().unwrap() = refuse;
    }

    fn reading(&self, batch: Batch) {
        self.reads.lock().unwrap().push(batch);
    }
}

fn backend_down() -> WriteRefused {
    WriteRefused::Backend(BackendError::Internal {
        source: "the Backend is down".into(),
    })
}

fn calls(wire: &Arc<Wire>) -> CallUseCases {
    let mut calls = unused_calls();
    let on = Arc::clone(wire);
    calls.append_item = Arc::new(move |_writer, seq, payload| {
        let on = Arc::clone(&on);
        Box::pin(async move {
            if *on.refusing_appends.lock().unwrap() {
                return Err(backend_down());
            }
            on.record(Asked::Item { seq, payload });
            Ok(())
        })
    });
    let on = Arc::clone(wire);
    calls.append_end = Arc::new(move |_writer, seq| {
        let on = Arc::clone(&on);
        Box::pin(async move {
            if *on.refusing_appends.lock().unwrap() {
                return Err(backend_down());
            }
            on.record(Asked::End { seq });
            Ok(())
        })
    });
    let on = Arc::clone(wire);
    calls.count_stream_item = Arc::new(move |_op, direction| on.record(Asked::Counted(direction)));
    let on = Arc::clone(wire);
    calls.grant_credits = Arc::new(move |grants, items, bytes| {
        let on = Arc::clone(&on);
        Box::pin(async move {
            on.record(Asked::Granted { items, bytes });
            let granted = if *on.refusing_grants.lock().unwrap() {
                Err(backend_down())
            } else {
                Ok(())
            };
            (grants, granted)
        })
    });
    let on = Arc::clone(wire);
    calls.interrupt_stream = Arc::new(move |_call, detail_code| {
        let on = Arc::clone(&on);
        Box::pin(async move {
            on.record(Asked::Interrupted(detail_code));
            if *on.refusing_interrupts.lock().unwrap() {
                return Err(BackendError::Internal {
                    source: "the Backend is down".into(),
                });
            }
            Ok(())
        })
    });
    let on = Arc::clone(wire);
    calls.read_stream = Arc::new(move |reader| {
        let on = Arc::clone(&on);
        Box::pin(async move {
            let mut reads = on.reads.lock().unwrap();
            let batch = if reads.is_empty() {
                Batch {
                    entries: Vec::new(),
                    more: false,
                    gap: false,
                }
            } else {
                reads.remove(0)
            };
            (reader, Ok(batch))
        })
    });
    calls
}

fn call_of(pattern: ExchangePattern) -> AdmittedCall {
    AdmittedCall {
        prefer: None,
        plan: DispatchPlan::Unicast,
        call_id: CallId::generate(),
        op: "acme.orders.v1.Orders/Create"
            .parse::<OpId>()
            .expect("an op id"),
        revision: 1,
        admitted_at: Ts::try_from(1).expect("a timestamp"),
        deadline: Ts::try_from(2).expect("a timestamp"),
        effective_timeout: std::time::Duration::from_secs(30),
        effective_wait_for_responder: std::time::Duration::ZERO,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
        group_limits: ostrel_backend::types::GroupLimits::default(),
        exchange_pattern: pattern,
        up_window: None,
        up_judge: None,
        log_trace: None,
        tenant: String::new(),
        encrypt_payloads: false,
    }
}

fn stream_of(pattern: ExchangePattern) -> CallerStream {
    CallerStream::of(&call_of(pattern)).expect("the pattern takes frames of its caller")
}

/// What a sink was told, and whether it still reaches its caller.
#[derive(Default)]
struct Told {
    items: Vec<(u64, Vec<u8>)>,
    gone: bool,
}

impl StreamSink for Told {
    fn item(&mut self, seq: u64, payload: &[u8]) -> impl Future<Output = Open> + Send {
        self.items.push((seq, payload.to_vec()));
        std::future::ready(if self.gone { Open::No } else { Open::Yes })
    }

    fn credits(&mut self, _credits: Credits) -> impl Future<Output = Open> + Send {
        std::future::ready(Open::Yes)
    }
}

fn entry(seq: u64, payload: &'static str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: payload.into(),
        charged: u64::try_from(payload.len()).expect("a test payload fits"),
    }
}

#[test]
fn a_call_no_caller_sends_frames_for_has_no_stream_and_nor_does_a_call_it_joined() {
    assert!(CallerStream::of(&call_of(ExchangePattern::RequestResponse)).is_none());
    let joined = AdmittedCall {
        attached: true,
        ..call_of(ExchangePattern::Channel)
    };
    assert!(CallerStream::of(&joined).is_none());
}

#[tokio::test]
async fn an_item_of_the_caller_is_written_as_it_numbered_it_and_counted_once() {
    let wire = Arc::new(Wire::default());
    let mut stream = stream_of(ExchangePattern::StreamRequest);

    let taken = stream
        .take(
            &calls(&wire),
            StreamFrame::Item {
                seq: 3,
                payload: b"abc".to_vec(),
            },
        )
        .await;

    assert!(taken.is_ok(), "{taken:?}");
    assert_eq!(
        wire.asked(),
        vec![
            Asked::Item {
                seq: 3,
                payload: b"abc".to_vec()
            },
            Asked::Counted(ItemDirection::Up)
        ]
    );
}

#[tokio::test]
async fn an_item_the_channel_refuses_is_refused_to_the_caller_and_not_counted() {
    let wire = Arc::new(Wire::default());
    Wire::refuse(&wire.refusing_appends, true);
    let mut stream = stream_of(ExchangePattern::StreamRequest);

    let taken = stream
        .take(
            &calls(&wire),
            StreamFrame::Item {
                seq: 1,
                payload: b"x".to_vec(),
            },
        )
        .await;

    assert!(matches!(taken, Err(WriteRefused::Backend(_))), "{taken:?}");
    assert_eq!(wire.asked(), Vec::new());
}

#[tokio::test]
async fn the_half_close_of_the_caller_is_written_as_the_end_it_numbered_and_one_the_channel_refuses_is_refused()
 {
    let wire = Arc::new(Wire::default());
    let mut stream = stream_of(ExchangePattern::StreamRequest);

    assert!(
        stream
            .take(&calls(&wire), StreamFrame::HalfClose { seq: 5 })
            .await
            .is_ok()
    );
    Wire::refuse(&wire.refusing_appends, true);
    let refused = stream
        .take(&calls(&wire), StreamFrame::HalfClose { seq: 6 })
        .await;

    assert_eq!(wire.asked(), vec![Asked::End { seq: 5 }]);
    assert!(matches!(refused, Err(WriteRefused::Backend(_))));
}

#[tokio::test]
async fn the_credits_of_the_caller_are_granted_on_the_channel_it_receives_on() {
    let wire = Arc::new(Wire::default());
    let mut stream = stream_of(ExchangePattern::RequestStream);

    let taken = stream
        .take(
            &calls(&wire),
            StreamFrame::Credits {
                items: 4,
                bytes: 100,
            },
        )
        .await;

    assert!(taken.is_ok(), "{taken:?}");
    assert_eq!(
        wire.asked(),
        vec![Asked::Granted {
            items: 4,
            bytes: 100
        }]
    );
}

#[tokio::test]
async fn a_grant_the_backend_failed_does_not_fail_the_frame_and_is_made_again_at_the_next_pass() {
    let wire = Arc::new(Wire::default());
    Wire::refuse(&wire.refusing_grants, true);
    let mut stream = stream_of(ExchangePattern::RequestStream);
    let calls = calls(&wire);

    let taken = stream
        .take(
            &calls,
            StreamFrame::Credits {
                items: 2,
                bytes: 10,
            },
        )
        .await;
    Wire::refuse(&wire.refusing_grants, false);
    let open = stream
        .forward(&calls, Cause::Due, &mut Told::default())
        .await;

    assert!(taken.is_ok(), "{taken:?}");
    assert_eq!(open, Open::Yes);
    assert_eq!(
        wire.asked(),
        vec![
            Asked::Granted {
                items: 2,
                bytes: 10
            },
            Asked::Granted { items: 0, bytes: 0 },
        ],
        "the second asks for nothing more: the credit it carries waits for the Backend"
    );
}

#[tokio::test]
async fn the_items_the_responder_wrote_are_sent_to_the_caller_in_order_and_a_read_that_found_the_end_is_complete()
 {
    let wire = Arc::new(Wire::default());
    wire.reading(Batch {
        entries: vec![entry(1, "a"), entry(2, "bc")],
        more: false,
        gap: false,
    });
    let mut stream = stream_of(ExchangePattern::RequestStream);
    let mut told = Told::default();

    let drained = stream.drain(&calls(&wire), &mut told).await;

    assert_eq!(drained, Drained::Complete);
    assert_eq!(told.items, vec![(1, b"a".to_vec()), (2, b"bc".to_vec())]);
}

#[tokio::test]
async fn a_caller_that_can_no_longer_be_reached_ends_the_drain_as_gone() {
    let wire = Arc::new(Wire::default());
    wire.reading(Batch {
        entries: vec![entry(1, "a"), entry(2, "b")],
        more: false,
        gap: false,
    });
    let mut stream = stream_of(ExchangePattern::RequestStream);
    let mut told = Told {
        gone: true,
        ..Told::default()
    };

    let drained = stream.drain(&calls(&wire), &mut told).await;

    assert_eq!(drained, Drained::Gone);
    assert_eq!(
        told.items.len(),
        1,
        "nothing is sent past the first refusal"
    );
}

#[tokio::test]
async fn a_gap_in_the_channel_ends_the_call_interrupted_by_its_code_once_and_leaves_the_drain_incomplete()
 {
    let wire = Arc::new(Wire::default());
    wire.reading(Batch {
        entries: vec![entry(1, "a")],
        more: false,
        gap: true,
    });
    wire.reading(Batch {
        entries: Vec::new(),
        more: false,
        gap: true,
    });
    let mut stream = stream_of(ExchangePattern::RequestStream);
    let calls = calls(&wire);
    let mut told = Told::default();

    let first = stream.drain(&calls, &mut told).await;
    let second = stream.drain(&calls, &mut told).await;

    assert_eq!((first, second), (Drained::Incomplete, Drained::Incomplete));
    assert_eq!(
        wire.asked(),
        vec![Asked::Interrupted(Some(
            ostrel_gateway_proto::detail_code::SEQ_GAP
        ))],
        "the Backend is asked once while it took the end"
    );
}

#[tokio::test]
async fn a_gap_the_backend_did_not_take_is_asked_again_at_the_next_pass() {
    let wire = Arc::new(Wire::default());
    Wire::refuse(&wire.refusing_interrupts, true);
    for _ in 0..2 {
        wire.reading(Batch {
            entries: Vec::new(),
            more: false,
            gap: true,
        });
    }
    let mut stream = stream_of(ExchangePattern::RequestStream);
    let calls = calls(&wire);

    stream.drain(&calls, &mut Told::default()).await;
    stream.drain(&calls, &mut Told::default()).await;

    assert_eq!(
        wire.asked(),
        vec![
            Asked::Interrupted(Some(ostrel_gateway_proto::detail_code::SEQ_GAP)),
            Asked::Interrupted(Some(ostrel_gateway_proto::detail_code::SEQ_GAP)),
        ]
    );
}

#[tokio::test]
async fn a_stream_the_node_could_not_tell_is_ended_interrupted_with_no_code_and_says_whether_the_backend_took_it()
 {
    let wire = Arc::new(Wire::default());
    let stream = stream_of(ExchangePattern::RequestStream);
    let calls = calls(&wire);

    assert!(stream.end_interrupted(&calls).await);
    Wire::refuse(&wire.refusing_interrupts, true);
    assert!(!stream.end_interrupted(&calls).await);

    assert_eq!(
        wire.asked(),
        vec![Asked::Interrupted(None), Asked::Interrupted(None)]
    );
}
