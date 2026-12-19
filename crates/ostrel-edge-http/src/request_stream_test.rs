//! A `REQUEST_STREAM` op answered as an event stream: the items the Responder writes are events, and the credits
//! the Responder is granted follow the body as the connection takes it.

use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{Method, Response};
use futures_util::{FutureExt as _, Stream, StreamExt as _};
use ostrel_core::admission::AdmittedCall;
use ostrel_core::attachments::{Polled, Reported, Waiting};
use ostrel_core::call_use_cases::{CallUseCases, GrantCredits, ReadStream};
use ostrel_core::cancellation::CancelResult;
use ostrel_core::responders::BackendError;
use ostrel_core::stream_reader::{Batch, ReadFailed, StreamItem};
use ostrel_core::stream_writer::WriteRefused;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode, Progress};
use ostrel_values::Ts;
use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore};

use crate::http_calls_support::{Rig, finished, reading, rig, telling, unreadable, unused_calls};
use crate::test_support::{Node, admitted_call, calling_client};

const CREATE: &str = "/v1/ops/acme.orders.v1.Orders/Create";
const FAILURE_BOUND: Duration = Duration::from_secs(30);
const LONG: Duration = Duration::from_hours(1);
const CLIENT: &str = "legacy-batch";

type Chunks = Pin<Box<dyn Stream<Item = Result<Bytes, axum::Error>> + Send>>;

/// One event of the body, as the client reads it.
#[derive(Debug, PartialEq)]
struct Frame {
    id: Option<u64>,
    name: String,
    data: Value,
}

/// The body of a response, read the way a connection reads it: a read past an item is what tells the node the
/// connection took the item.
struct Connection {
    chunks: Chunks,
    channel: Channel,
    after_item: bool,
}

impl Connection {
    fn of(response: Response<Body>, channel: &Channel) -> Self {
        Self {
            chunks: Box::pin(response.into_body().into_data_stream()),
            channel: channel.clone(),
            after_item: false,
        }
    }

    fn moved_past_the_item(&mut self) {
        if std::mem::take(&mut self.after_item) {
            self.channel.moved_past.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Asks the body for the next chunk once and goes on: what the connection does when it can take more.
    fn poll_once(&mut self) {
        self.moved_past_the_item();
        assert!(self.chunks.next().now_or_never().is_none());
    }

    async fn next(&mut self) -> Frame {
        self.moved_past_the_item();
        let chunk = tokio::time::timeout(FAILURE_BOUND, self.chunks.next())
            .await
            .expect("an event arrives")
            .expect("the body is open")
            .expect("a chunk");
        let text = String::from_utf8(chunk.to_vec()).expect("text");
        let mut lines = text
            .strip_suffix("\n\n")
            .unwrap_or_else(|| panic!("a blank line ends {text:?}"))
            .split('\n')
            .peekable();
        let id = lines.next_if(|line| line.starts_with("id: ")).map(|line| {
            line.strip_prefix("id: ")
                .and_then(|number| number.parse().ok())
                .expect("a number")
        });
        let name = lines
            .next()
            .and_then(|line| line.strip_prefix("event: "))
            .unwrap_or_else(|| panic!("an event, got {text:?}"))
            .to_owned();
        let data = lines
            .next()
            .and_then(|line| line.strip_prefix("data: "))
            .unwrap_or_else(|| panic!("event data, got {text:?}"));
        self.after_item = name == "item";
        Frame {
            id,
            name,
            data: serde_json::from_str(data).expect("JSON data"),
        }
    }

    async fn keepalive(&mut self) {
        self.moved_past_the_item();
        let chunk = tokio::time::timeout(FAILURE_BOUND, self.chunks.next())
            .await
            .expect("a keepalive arrives")
            .expect("the body is open")
            .expect("a chunk");
        assert_eq!(chunk.as_ref(), b": ka\n\n");
    }

    async fn ended(&mut self) {
        let next = tokio::time::timeout(FAILURE_BOUND, self.chunks.next())
            .await
            .expect("the body ends");
        assert!(next.is_none(), "the body ends, got {next:?}");
    }
}

/// What the first read of the call does besides answering: reports progress, and waits for the test to let it go.
#[derive(Default, Clone, Copy)]
struct FirstRead {
    reports_progress: bool,
    held: bool,
}

/// Whether the next read of the channel waits for the test to let it go.
#[derive(Default, PartialEq)]
enum Reads {
    #[default]
    Free,
    Held,
    Inside,
}

#[derive(Default)]
struct Inner {
    window: u64,
    appended: Vec<Vec<u8>>,
    ended: bool,
    cursor: usize,
    reads: usize,
    fail_reads_from: Option<usize>,
    reads_are: Reads,
    /// How many items the Responder still writes when it is granted credit, `None` where the test appended them.
    responder: Option<usize>,
    blocked: bool,
    granted: Vec<(u32, u64)>,
    violations: Vec<String>,
    cancels: Vec<String>,
    /// How the call ends once the test lets it.
    finish: Option<OutcomeCode>,
    /// Every grant the Backend was asked for, failed or not.
    attempts: usize,
    /// What the first read of the call does besides answering.
    first_read: FirstRead,
    /// How many of the next grants the Backend fails.
    grants_to_fail: usize,
    failed_grants: usize,
    /// What the grants asked for that no grant carried yet.
    pending: (u32, u64),
    interrupted: Vec<CallId>,
    /// The detail code each interruption carried.
    interrupt_details: Vec<Option<&'static str>>,
    /// The reads from this one on find the channel with a gap.
    gap_from_read: Option<usize>,
}

/// The channel of the Responder and the call it writes it for, as the use cases of the node see them.
#[derive(Clone)]
struct Channel {
    inner: Arc<Mutex<Inner>>,
    changed: Arc<Notify>,
    release: Arc<Semaphore>,
    release_polls: Arc<Semaphore>,
    moved_past: Arc<AtomicU64>,
}

impl Default for Channel {
    fn default() -> Self {
        Self {
            inner: Arc::default(),
            changed: Arc::default(),
            release: Arc::new(Semaphore::new(0)),
            release_polls: Arc::new(Semaphore::new(0)),
            moved_past: Arc::default(),
        }
    }
}

impl Channel {
    fn with_window(window: u64) -> Self {
        let channel = Self::default();
        channel.inner.lock().unwrap().window = window;
        channel
    }

    fn append(&self, payload: &[u8]) {
        self.inner.lock().unwrap().appended.push(payload.to_vec());
        self.changed.notify_one();
    }

    fn end(&self) {
        self.inner.lock().unwrap().ended = true;
    }

    fn finish_call(&self) {
        self.inner.lock().unwrap().finish = Some(OutcomeCode::Ok);
    }

    fn gap_from_read(&self, read: usize) {
        self.inner.lock().unwrap().gap_from_read = Some(read);
    }

    fn finish_call_interrupted(&self) {
        self.inner.lock().unwrap().finish = Some(OutcomeCode::StreamInterrupted);
    }

    fn fail_reads_from(&self, read: usize) {
        self.inner.lock().unwrap().fail_reads_from = Some(read);
    }

    fn report_progress(&self) {
        self.inner.lock().unwrap().first_read.reports_progress = true;
    }

    fn hold_the_first_read_of_the_call(&self) {
        self.inner.lock().unwrap().first_read.held = true;
    }

    fn fail_the_next_grants(&self, count: usize) {
        self.inner.lock().unwrap().grants_to_fail = count;
    }

    fn hold_reads(&self) {
        self.inner.lock().unwrap().reads_are = Reads::Held;
    }

    /// The Responder writes `items` items of the length of their number, as the credit it is granted allows.
    fn responder_writes(&self, items: usize) {
        self.inner.lock().unwrap().responder = Some(items);
    }

    async fn until(&self, what: &str, condition: impl Fn(&Inner) -> bool) {
        let waiting = async {
            loop {
                let changed = self.changed.notified();
                if condition(&self.inner.lock().unwrap()) {
                    return;
                }
                changed.await;
            }
        };
        tokio::time::timeout(FAILURE_BOUND, waiting)
            .await
            .unwrap_or_else(|_elapsed| panic!("never came to be: {what}"));
    }

    fn granted_total(inner: &Inner) -> u64 {
        inner.window
            + inner
                .granted
                .iter()
                .map(|(items, _)| u64::from(*items))
                .sum::<u64>()
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap()
    }

    fn read(&self) -> Result<Batch, ReadFailed> {
        let mut inner = self.locked();
        let read = inner.reads;
        inner.reads += 1;
        if inner.fail_reads_from.is_some_and(|from| read >= from) {
            return Err(ReadFailed::from(BackendError::Invalid {
                detail: "the read of the test failed".to_owned(),
            }));
        }
        let gap = inner.gap_from_read.is_some_and(|from| read >= from);
        if let Some(total) = inner.responder {
            while inner.appended.len() < total
                && (inner.appended.len() as u64) < Self::granted_total(&inner)
            {
                let length = inner.appended.len() + 1;
                inner.appended.push(vec![0; length]);
                let appended = inner.appended.len() as u64;
                let moved = self.moved_past.load(Ordering::SeqCst);
                if appended - moved > inner.window {
                    inner
                        .violations
                        .push(format!("{appended} appended with {moved} moved past"));
                }
            }
            inner.blocked = inner.appended.len() < total;
            if inner.appended.len() == total {
                inner.ended = true;
            }
        }
        let mut entries = Vec::new();
        while inner.cursor < inner.appended.len() && entries.len() < 16 {
            entries.push(StreamItem::Item {
                seq: inner.cursor as u64 + 1,
                payload: Bytes::from(inner.appended[inner.cursor].clone()),
                charged: inner.appended[inner.cursor].len() as u64,
            });
            inner.cursor += 1;
        }
        if inner.ended && inner.cursor == inner.appended.len() {
            entries.push(StreamItem::End {
                seq: inner.cursor as u64 + 1,
            });
        }
        drop(inner);
        self.changed.notify_one();
        Ok(Batch {
            entries,
            more: false,
            gap,
        })
    }

    fn reading(&self) -> ReadStream {
        let channel = self.clone();
        Arc::new(move |reader| {
            let channel = channel.clone();
            Box::pin(async move {
                let holding = {
                    let mut inner = channel.inner.lock().unwrap();
                    let holding = inner.reads_are == Reads::Held;
                    inner.reads_are = if holding { Reads::Inside } else { Reads::Free };
                    holding
                };
                if holding {
                    channel.changed.notify_one();
                    channel
                        .release
                        .acquire()
                        .await
                        .expect("the release stays open")
                        .forget();
                }
                let read = channel.read();
                (reader, read)
            })
        })
    }

    fn granting(&self) -> GrantCredits {
        let channel = self.clone();
        Arc::new(move |grants, items, bytes| {
            let channel = channel.clone();
            Box::pin(async move {
                let granted = {
                    let mut inner = channel.inner.lock().unwrap();
                    inner.attempts += 1;
                    inner.pending = (inner.pending.0 + items, inner.pending.1 + bytes);
                    if inner.pending == (0, 0) {
                        Ok(())
                    } else if inner.grants_to_fail > 0 {
                        inner.grants_to_fail -= 1;
                        inner.failed_grants += 1;
                        Err(WriteRefused::Backend(BackendError::Invalid {
                            detail: "the grant of the test failed".to_owned(),
                        }))
                    } else {
                        let carried = std::mem::take(&mut inner.pending);
                        inner.granted.push(carried);
                        let moved = channel.moved_past.load(Ordering::SeqCst);
                        let total = inner
                            .granted
                            .iter()
                            .map(|(items, _)| u64::from(*items))
                            .sum::<u64>();
                        if total > moved {
                            inner
                                .violations
                                .push(format!("{total} items granted with {moved} moved past"));
                        }
                        Ok(())
                    }
                };
                channel.changed.notify_one();
                (grants, granted)
            })
        })
    }

    fn calls(&self) -> CallUseCases {
        let mut calls = unused_calls();
        calls.read_stream = self.reading();
        calls.grant_credits = self.granting();
        let channel = self.clone();
        calls.poll_branches = Arc::new(move |_, _| {
            let channel = channel.clone();
            Box::pin(async move {
                let (finish, held, progress) = {
                    let mut inner = channel.inner.lock().unwrap();
                    let first = std::mem::take(&mut inner.first_read);
                    (inner.finish, first.held, first.reports_progress)
                };
                if held {
                    channel
                        .release_polls
                        .acquire()
                        .await
                        .expect("the release stays open")
                        .forget();
                }
                Ok(Polled {
                    branches: Vec::new(),
                    waiting: match finish {
                        Some(code) => Waiting::Answered(finished(code, b"")),
                        None => Waiting::Poll { after: LONG },
                    },
                    progress: progress.then(|| Reported {
                        report: Progress {
                            percent: Some(40),
                            message: "packing".to_owned(),
                            at: None,
                        },
                        read_at: Ts::try_from(1_800_000_001_000_000).expect("an instant"),
                    }),
                })
            })
        });
        let channel = self.clone();
        calls.cancel_unruled = Arc::new(move |call_id, client, reason| {
            let channel = channel.clone();
            Box::pin(async move {
                channel
                    .inner
                    .lock()
                    .unwrap()
                    .cancels
                    .push(format!("{call_id} {client} {}", reason.as_str()));
                channel.changed.notify_one();
                Ok(CancelResult::NotFound)
            })
        });
        let channel = self.clone();
        calls.interrupt_stream = Arc::new(move |call_id, detail| {
            let channel = channel.clone();
            Box::pin(async move {
                let mut inner = channel.inner.lock().unwrap();
                inner.interrupted.push(call_id);
                inner.interrupt_details.push(detail);
                drop(inner);
                channel.changed.notify_one();
                Ok(())
            })
        });
        calls
    }
}

fn request_stream() -> AdmittedCall {
    let mut admitted = admitted_call();
    admitted.exchange_pattern = ExchangePattern::RequestStream;
    admitted
}

async fn invoke(rig: &Rig) -> Response<Body> {
    rig.call(
        Method::POST,
        CREATE,
        &[("accept", "text/event-stream")],
        b"{}",
    )
    .await
}

fn the_rig(admitted: &AdmittedCall, channel: &Channel, readable: bool) -> Rig {
    let node = Node::default().programmed(Ok((calling_client(), admitted.clone())));
    let telling = if readable {
        reading(telling(false))
    } else {
        unreadable()
    };
    rig(&node, channel.calls(), telling)
}

fn item(id: u64, told: usize) -> Frame {
    Frame {
        id: Some(id),
        name: "item".to_owned(),
        data: json!({"told": told}),
    }
}

fn departure_of(call_id: impl std::fmt::Display) -> String {
    format!("{call_id} {CLIENT} CALLER_DETACHED")
}

#[tokio::test(start_paused = true)]
async fn the_items_of_a_request_stream_are_events_numbered_by_their_seq_and_its_final_tells_no_result()
 {
    let admitted = request_stream();
    let channel = Channel::default();
    channel.append(b"ab");
    channel.append(b"cde");
    channel.end();
    channel.finish_call();
    let rig = the_rig(&admitted, &channel, true);

    let mut body = Connection::of(invoke(&rig).await, &channel);

    assert_eq!(body.next().await.name, "accepted");
    assert_eq!(body.next().await, item(1, 2));
    assert_eq!(body.next().await, item(2, 3));
    assert_eq!(
        body.next().await,
        Frame {
            id: None,
            name: "final".to_owned(),
            data: json!({"outcome": {
                "code": "OK", "executed": "YES", "detailCode": "", "attempts": 1
            }}),
        }
    );
    body.ended().await;
}

#[tokio::test(start_paused = true)]
async fn credits_are_granted_for_an_item_only_once_the_body_was_polled_past_it() {
    let admitted = request_stream();
    let channel = Channel::default();
    channel.append(b"ab");
    channel.append(b"cde");
    channel.append(b"fghi");
    let rig = the_rig(&admitted, &channel, true);
    let mut body = Connection::of(invoke(&rig).await, &channel);

    assert_eq!(body.next().await.name, "accepted");
    assert_eq!(body.next().await, item(1, 2));
    assert_eq!(body.next().await, item(2, 3));
    assert_eq!(body.next().await, item(3, 4));
    body.poll_once();

    channel
        .until("every item was granted back", |inner| {
            inner.granted.len() == 3
        })
        .await;
    let inner = channel.inner.lock().unwrap();
    assert_eq!(inner.granted, vec![(1, 2), (1, 3), (1, 4)]);
    assert_eq!(inner.violations, Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_slow_reader_holds_what_the_responder_has_written_to_the_window() {
    const WINDOW: u64 = 2;
    const ITEMS: usize = 7;
    let admitted = request_stream();
    let channel = Channel::with_window(WINDOW);
    channel.responder_writes(ITEMS);
    let rig = the_rig(&admitted, &channel, true);
    let wake = {
        let channel = channel.clone();
        let poll = rig.poll.clone();
        tokio::spawn(async move {
            let mut woken = 0;
            loop {
                channel
                    .until("a grant", |inner| inner.granted.len() > woken)
                    .await;
                woken += 1;
                poll.end_all();
            }
        })
    };
    let mut body = Connection::of(invoke(&rig).await, &channel);

    assert_eq!(body.next().await.name, "accepted");
    channel
        .until("the Responder waits for credit", |inner| {
            inner.blocked && inner.appended.len() == 2
        })
        .await;
    for number in 1..=ITEMS {
        assert_eq!(body.next().await, item(number as u64, number));
    }
    body.poll_once();

    let inner = channel.inner.lock().unwrap();
    assert_eq!(inner.appended.len(), ITEMS);
    assert_eq!(inner.violations, Vec::<String>::new());
    wake.abort();
}

#[tokio::test(start_paused = true)]
async fn an_item_the_revision_cannot_tell_ends_the_stream_with_an_internal_final_and_ends_the_call_interrupted_and_not_detached()
 {
    let admitted = request_stream();
    let channel = Channel::default();
    channel.append(b"ab");
    let rig = the_rig(&admitted, &channel, false);
    let mut body = Connection::of(invoke(&rig).await, &channel);

    assert_eq!(body.next().await.name, "accepted");
    assert_eq!(
        body.next().await,
        Frame {
            id: None,
            name: "final".to_owned(),
            data: json!({"outcome": {
                "code": "INTERNAL",
                "executed": "UNKNOWN",
                "detail": "the result of the call cannot be told",
                "detailCode": "",
                "attempts": 0,
            }}),
        }
    );
    body.ended().await;
    channel
        .until("the call was ended interrupted", |inner| {
            !inner.interrupted.is_empty()
        })
        .await;
    rig.keepalive.dropped(1).await;
    let inner = channel.inner.lock().unwrap();
    assert_eq!(inner.interrupted, vec![admitted.call_id]);
    assert_eq!(
        inner.cancels,
        Vec::<String>::new(),
        "the client did not leave, so the record does not say it did"
    );
}

#[tokio::test(start_paused = true)]
async fn a_channel_found_with_a_gap_ends_the_call_interrupted_with_seq_gap_once_however_often_it_is_read_again()
 {
    let admitted = request_stream();
    let channel = Channel::default();
    channel.append(b"ab");
    channel.gap_from_read(0);
    let rig = the_rig(&admitted, &channel, true);
    let mut body = Connection::of(invoke(&rig).await, &channel);

    assert_eq!(body.next().await.name, "accepted");
    channel
        .until("the call was ended for the gap", |inner| {
            !inner.interrupted.is_empty()
        })
        .await;
    channel.append(b"cd");
    channel.append(b"ef");
    tokio::time::sleep(Duration::from_secs(30)).await;

    let inner = channel.inner.lock().unwrap();
    assert_eq!(inner.interrupted, vec![admitted.call_id]);
    assert_eq!(inner.interrupt_details, vec![Some("SEQ_GAP")]);
}

#[tokio::test(start_paused = true)]
async fn items_the_node_could_not_read_before_the_call_ended_end_the_stream_interrupted() {
    let admitted = request_stream();
    let channel = Channel::default();
    channel.append(b"ab");
    channel.fail_reads_from(0);
    channel.finish_call();
    let rig = the_rig(&admitted, &channel, true);
    let mut body = Connection::of(invoke(&rig).await, &channel);

    assert_eq!(body.next().await.name, "accepted");
    assert_eq!(
        body.next().await,
        Frame {
            id: None,
            name: "final".to_owned(),
            data: json!({"outcome": {
                "code": "STREAM_INTERRUPTED",
                "executed": "UNKNOWN",
                "detail": "not every item the Responder sent could be forwarded",
                "detailCode": "",
                "attempts": 0,
            }}),
        }
    );
    body.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_request_stream_the_draining_node_ended_interrupted_ends_with_that_final_and_no_reconnect()
 {
    let admitted = request_stream();
    let channel = Channel::default();
    channel.append(b"ab");
    let rig = the_rig(&admitted, &channel, true);
    let mut body = Connection::of(invoke(&rig).await, &channel);

    assert_eq!(body.next().await.name, "accepted");
    assert_eq!(body.next().await, item(1, 2));
    rig.keepalive.asked(1).await;
    rig.drain.start();
    rig.keepalive.end(0);
    rig.keepalive.asked(2).await;
    body.keepalive().await;
    channel.finish_call_interrupted();
    rig.poll.end(rig.poll.durations().len() - 1);
    assert_eq!(
        body.next().await,
        Frame {
            id: None,
            name: "final".to_owned(),
            data: json!({"outcome": {
                "code": "STREAM_INTERRUPTED", "executed": "YES", "detailCode": "", "attempts": 1
            }}),
        }
    );
    body.ended().await;
    assert_eq!(
        channel.inner.lock().unwrap().cancels,
        Vec::<String>::new(),
        "the node ended the call, so nobody cancelled it"
    );
}

#[tokio::test(start_paused = true)]
async fn a_client_that_drops_the_body_has_its_request_stream_cancelled_as_detached() {
    let admitted = request_stream();
    let channel = Channel::default();
    let rig = the_rig(&admitted, &channel, true);
    let mut body = Connection::of(invoke(&rig).await, &channel);
    assert_eq!(body.next().await.name, "accepted");

    drop(body);

    channel
        .until("the call was cancelled", |inner| !inner.cancels.is_empty())
        .await;
    assert_eq!(
        channel.inner.lock().unwrap().cancels,
        vec![departure_of(admitted.call_id)]
    );
}

/// A request stream whose node is inside a read of the channel, with the body dropped and the drain begun in the
/// order `drop_first` says, and the conversation let go on. The cancels asked once the conversation ended: the
/// calls it was given are dropped only with it, which the test waits for, so that a cancel that came after an
/// await is counted.
async fn left_while_draining(drop_first: bool) -> Vec<String> {
    let admitted = request_stream();
    let channel = Channel::default();
    channel.hold_reads();
    let (ended, conversation_over) = tokio::sync::oneshot::channel::<()>();
    let held_by_the_conversation = Arc::new(ended);
    let mut calls = channel.calls();
    let cancel = Arc::clone(&calls.cancel_unruled);
    calls.cancel_unruled = Arc::new(move |call_id, client, reason| {
        let _held = &held_by_the_conversation;
        cancel(call_id, client, reason)
    });
    let node = Node::default().programmed(Ok((calling_client(), admitted.clone())));
    let rig = rig(&node, calls, reading(telling(false)));
    let response = invoke(&rig).await;
    channel
        .until("the conversation is inside a read", |inner| {
            inner.reads_are == Reads::Inside
        })
        .await;

    if drop_first {
        drop(response);
        rig.drain.start();
    } else {
        rig.drain.start();
        drop(response);
    }
    channel.release.add_permits(1);

    rig.keepalive.dropped(1).await;
    drop(rig.router);
    tokio::time::timeout(FAILURE_BOUND, conversation_over)
        .await
        .expect("the conversation ends")
        .expect_err("nothing is sent through the guard");
    channel.inner.lock().unwrap().cancels.clone()
}

#[tokio::test(start_paused = true)]
async fn a_body_dropped_after_the_drain_began_is_not_the_departure_of_its_caller() {
    assert_eq!(left_while_draining(false).await, Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_body_dropped_before_the_drain_began_and_found_after_it_is_not_the_departure_of_its_caller()
 {
    assert_eq!(left_while_draining(true).await, Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_body_dropped_before_accepted_was_written_has_its_request_stream_cancelled_as_detached() {
    let admitted = request_stream();
    let channel = Channel::default();
    let rig = the_rig(&admitted, &channel, true);

    drop(invoke(&rig).await);

    channel
        .until("the call was cancelled", |inner| !inner.cancels.is_empty())
        .await;
    assert_eq!(
        channel.inner.lock().unwrap().cancels,
        vec![departure_of(admitted.call_id)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_body_dropped_before_accepted_was_written_while_the_node_drains_is_not_the_departure_of_its_caller()
 {
    let admitted = request_stream();
    let channel = Channel::default();
    let (ended, conversation_over) = tokio::sync::oneshot::channel::<()>();
    let held_by_the_conversation = Arc::new(ended);
    let mut calls = channel.calls();
    let cancel = Arc::clone(&calls.cancel_unruled);
    calls.cancel_unruled = Arc::new(move |call_id, client, reason| {
        let _held = &held_by_the_conversation;
        cancel(call_id, client, reason)
    });
    let node = Node::default().programmed(Ok((calling_client(), admitted.clone())));
    let rig = rig(&node, calls, reading(telling(false)));
    rig.drain.start();

    drop(invoke(&rig).await);
    drop(rig.router);

    tokio::time::timeout(FAILURE_BOUND, conversation_over)
        .await
        .expect("the conversation ends")
        .expect_err("nothing is sent through the guard");
    assert_eq!(
        channel.inner.lock().unwrap().cancels,
        Vec::<String>::new(),
        "the drain, not the caller, ended the stream"
    );
}

/// A call of `pattern` whose first read reports progress, which the test lets go once the body was dropped.
async fn progress_read_after_the_body_was_dropped(
    pattern: ExchangePattern,
) -> (Channel, Rig, CallId) {
    let mut admitted = admitted_call();
    admitted.exchange_pattern = pattern;
    let channel = Channel::default();
    channel.report_progress();
    channel.hold_the_first_read_of_the_call();
    let rig = the_rig(&admitted, &channel, true);
    let mut body = Connection::of(invoke(&rig).await, &channel);
    assert_eq!(body.next().await.name, "accepted");
    drop(body);
    channel.release_polls.add_permits(1);
    (channel, rig, admitted.call_id)
}

#[tokio::test(start_paused = true)]
async fn a_request_stream_caller_first_found_gone_by_a_progress_event_has_its_call_cancelled_as_detached()
 {
    let (channel, _rig, call_id) =
        progress_read_after_the_body_was_dropped(ExchangePattern::RequestStream).await;

    channel
        .until("the call was cancelled", |inner| !inner.cancels.is_empty())
        .await;
    assert_eq!(
        channel.inner.lock().unwrap().cancels,
        vec![departure_of(call_id)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_request_response_caller_first_found_gone_by_a_progress_event_leaves_its_call_running() {
    let (channel, rig, _call_id) =
        progress_read_after_the_body_was_dropped(ExchangePattern::RequestResponse).await;

    rig.keepalive.dropped(1).await;

    assert_eq!(channel.inner.lock().unwrap().cancels, Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_grant_the_backend_failed_is_made_again_on_the_next_poll_and_the_responder_goes_on() {
    const ITEMS: usize = 3;
    let admitted = request_stream();
    let channel = Channel::with_window(1);
    channel.responder_writes(ITEMS);
    channel.fail_the_next_grants(1);
    let rig = the_rig(&admitted, &channel, true);
    let wake = {
        let channel = channel.clone();
        let poll = rig.poll.clone();
        tokio::spawn(async move {
            let mut woken = 0;
            loop {
                channel
                    .until("a grant was asked for", |inner| inner.attempts > woken)
                    .await;
                woken += 1;
                poll.end_all();
            }
        })
    };
    let mut body = Connection::of(invoke(&rig).await, &channel);

    assert_eq!(body.next().await.name, "accepted");
    for number in 1..=ITEMS {
        assert_eq!(body.next().await, item(number as u64, number));
    }
    body.poll_once();

    channel
        .until("the items before the last were granted back", |inner| {
            inner.granted.len() >= ITEMS - 1
        })
        .await;
    let inner = channel.inner.lock().unwrap();
    assert_eq!(inner.failed_grants, 1);
    assert_eq!(inner.granted[..ITEMS - 1], [(1, 1), (1, 2)]);
    assert_eq!(inner.violations, Vec::<String>::new());
    wake.abort();
}
