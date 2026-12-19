//! Acceptance clause 4 of milestone M5: a slow reader of a request-stream over SSE bounds the memory the Backend
//! holds to the window, and closing the connection cancels the call.
//!
//! The node runs as a process, so no `duplex` can stand between it and its client. The reader is an HTTP/2
//! client whose stream window is a few events wide and which releases it only when the scenario says so: what
//! the connection can take is exactly that window, and a reader that has not released it is slow without any
//! time passing.

use std::error::Error;

use axum::http::Request as HttpRequest;
use bytes::Bytes;
use h2::RecvStream;
use h2::client::SendRequest;
use ostrel_contract_fixtures::billing_contract::pb::Invoice;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptRef, CancelAck, OutcomeCode, Result as WireResult, SessionItem, result as wire_result,
    session_client_frame, session_server_frame,
};
use ostrel_gateway_proto::ostrel::{OpOptions, StreamOptions};
use prost::Message as _;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;

use crate::http_support::{Web, client_token, http_listener, web_url};
use crate::session::{Session, frame, heartbeat_acked, next_frame, result_frame};
use crate::stream_capability::{WATCH, streaming_billing};
use crate::stream_invocation::{WINDOW_BYTES, WINDOW_ITEMS, invocation_of, serving};
use crate::support::{
    BILLING_PACKAGE, Test, cluster_with, on_a_manual_clock, with_tokens_out_of_reach_of_the_clock,
};

/// How many items the Responder has for the caller: far more than the window and what the connection takes.
const ITEMS: u32 = 40;

/// The bytes of events the stream of the reader takes before it has released any.
const READER_WINDOW: u32 = 128;

/// The bytes of the shortest event of an item the Responder writes, whose `id` is one digit.
const SHORTEST_EVENT: u32 = 45;

/// How many items of the Responder the node may have written past what the reader has read, besides the window:
/// the events that fit in the window of the reader's stream, and the one chunk the event channel of the body
/// holds before the connection takes it. That slot is also the slack a credit given at the moment an item is
/// written into the channel, and not when the body is polled past it, would use, so the scenarios below bound
/// the Backend by about twice the window and do not tell those two rules apart: the unit test
/// `the_credit_of_a_chunk_is_reported_when_the_body_is_polled_past_it_and_not_before` of the event writer does.
fn in_transit(window: u32) -> u64 {
    u64::from(window.div_ceil(SHORTEST_EVENT) + 1)
}

/// The smallest window a reader can take and still read: one byte. The connection then carries an event a byte
/// at a time, and what the Backend holds past the reader is the window of the op and the one event in transit.
const SMALLEST_WINDOW: u32 = 1;

/// The window of `Watch` in these scenarios, with no limit on how many items it carries: the Responder writes
/// far more than a window.
fn the_window_of_the_op(options: &mut OpOptions) {
    options.stream = Some(StreamOptions {
        window_items: Some(WINDOW_ITEMS),
        window_bytes: Some(WINDOW_BYTES),
        max_item_bytes: Some(64),
        ..StreamOptions::default()
    });
}

fn number(seq: u32) -> String {
    format!("INV-{seq:03}")
}

fn the_event_of_an_item(seq: u32) -> String {
    format!(
        "id: {seq}\nevent: item\ndata: {{\"number\":\"{}\"}}\n\n",
        number(seq)
    )
}

/// A node serving `Watch` over HTTP, a Responder holding a call of it, and a reader of that call whose
/// stream takes `READER_WINDOW` bytes and reads nothing until it is told to.
struct SlowReader {
    backend: Backend,
    responder: Responder,
    reader: Reader,
}

/// What the Backend holds of the call.
struct Backend {
    cluster: Cluster,
    call_id: CallId,
    /// How many items past the window of the op the node may have written past what the reader has read.
    in_transit: u64,
}

/// The Responder, which writes items as long as the credit it was given allows.
struct Responder {
    session: Session,
    attempt: AttemptRef,
    sent: u32,
    credit_items: u64,
    credit_bytes: u64,
}

struct Reader {
    body: RecvStream,
    unread: String,
    items_read: u64,
    _connection: JoinHandle<Result<(), h2::Error>>,
    _requests: SendRequest<Bytes>,
}

impl Reader {
    async fn open(url: &str, token: &str, window: u32) -> Result<Self, Box<dyn Error>> {
        let authority = url.trim_start_matches("http://");
        let tcp = TcpStream::connect(authority).await?;
        let (requests, connection) = h2::client::Builder::new()
            .initial_window_size(window)
            .handshake::<_, Bytes>(tcp)
            .await?;
        let connection = tokio::spawn(connection);
        let request = HttpRequest::post(format!("{url}/v1/ops/{WATCH}"))
            .header("authorization", format!("Bearer {token}"))
            .header("accept", "text/event-stream")
            .header("content-type", "application/json")
            .body(())?;
        let (response, mut sender) = requests
            .clone()
            .ready()
            .await?
            .send_request(request, false)?;
        sender.send_data(Bytes::from_static(br#"{"orderId":"one"}"#), true)?;
        let response = bounded("the response head of the stream", GRACE, response).await??;
        Ok(Self {
            body: response.into_body(),
            unread: String::new(),
            items_read: 0,
            _connection: connection,
            _requests: requests,
        })
    }

    /// Reads the next chunk of the body and releases the room it took, and answers whether the body ended.
    async fn read_a_chunk(&mut self) -> Result<bool, Box<dyn Error>> {
        let Some(chunk) = bounded("a chunk of the stream", GRACE, self.body.data()).await? else {
            return Ok(true);
        };
        let chunk = chunk?;
        self.body.flow_control().release_capacity(chunk.len())?;
        self.unread.push_str(std::str::from_utf8(&chunk)?);
        Ok(false)
    }

    /// The next whole event of the stream, or none where the body ended.
    async fn next_event(&mut self) -> Result<Option<String>, Box<dyn Error>> {
        loop {
            if let Some(end) = self.unread.find("\n\n") {
                let event: String = self.unread.drain(..end + 2).collect();
                if event.starts_with("id: ") {
                    self.items_read += 1;
                }
                return Ok(Some(event));
            }
            if self.read_a_chunk().await? {
                return Ok(None);
            }
        }
    }
}

impl SlowReader {
    async fn open_with_window(window: u32) -> Result<Self, Box<dyn Error>> {
        let mut options = on_a_manual_clock(1);
        options.extra.more_listeners = vec![http_listener(&Web::of_clients())];
        let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
        let contract =
            streaming_billing()?.with_op_options("Invoices", "Watch", the_window_of_the_op)?;
        let pushed = cluster
            .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
            .await?;
        assert_eq!(pushed.status, 200, "{:?}", pushed.body);
        let raw = cluster.raw_client(0).await?;
        let mut session = serving(&raw, &contract, WATCH).await?;
        let url = web_url(&cluster)?;
        let token = client_token(&cluster).await?;
        let reader = Reader::open(&url, &token, window).await?;
        let invocation = invocation_of(&mut session).await?;
        assert_eq!(
            (invocation.initial_credits, invocation.initial_credit_bytes),
            (WINDOW_ITEMS, WINDOW_BYTES),
            "the Responder is granted the window of the op"
        );
        let attempt = invocation.r#ref.ok_or("the invocation names no attempt")?;
        let call_id = attempt.call_id.parse()?;
        Ok(Self {
            backend: Backend {
                cluster,
                call_id,
                in_transit: in_transit(window),
            },
            responder: Responder {
                session,
                attempt,
                sent: 0,
                credit_items: u64::from(invocation.initial_credits),
                credit_bytes: invocation.initial_credit_bytes,
            },
            reader,
        })
    }

    /// Writes what the credit allows and asks the node, by a heartbeat that it answers after every frame it
    /// wrote before it, for the credit it has given back. Ends when nothing came back with the last answer, the
    /// Responder cannot send and the Backend says the credit granted is the credit used: the Responder waits for
    /// credit.
    async fn until_the_responder_waits_for_credit(&mut self) -> Test {
        loop {
            self.responder.send_what_the_credit_allows().await?;
            self.backend
                .assert_within_the_window(self.reader.items_read, "while the Responder writes")
                .await?;
            let (credit_before, sent_before) = (self.responder.credit_items, self.responder.sent);
            let frames = heartbeat_acked(&mut self.responder.session).await?;
            self.responder.take(frames);
            let (appended, granted) = self.backend.appended_and_granted().await?;
            if self.responder.credit_items == credit_before
                && self.responder.sent == sent_before
                && !self.responder.may_send()
                && appended == granted
            {
                return Ok(());
            }
        }
    }
}

impl Responder {
    fn take(&mut self, frames: Vec<session_server_frame::Frame>) {
        for frame in frames {
            if let session_server_frame::Frame::StreamCredits(credits) = frame {
                self.credit_items += u64::from(credits.items);
                self.credit_bytes += credits.bytes;
            }
        }
    }

    fn payload(seq: u32) -> Vec<u8> {
        Invoice {
            number: number(seq),
        }
        .encode_to_vec()
    }

    /// Whether the Responder may send its next item with the credit it holds.
    fn may_send(&self) -> bool {
        self.sent < ITEMS
            && self.credit_items > 0
            && self.credit_bytes >= Self::payload(self.sent + 1).len() as u64
    }

    async fn send_what_the_credit_allows(&mut self) -> Test {
        while self.may_send() {
            let seq = self.sent + 1;
            let payload = Self::payload(seq);
            self.credit_items -= 1;
            self.credit_bytes -= payload.len() as u64;
            self.session
                .send(frame(session_client_frame::Frame::Item(SessionItem {
                    r#ref: Some(self.attempt.clone()),
                    seq: u64::from(seq),
                    payload,
                })))
                .await?;
            self.sent = seq;
        }
        Ok(())
    }

    /// Writes every item of the Responder as the node gives credit back, and then its result.
    async fn writes_every_item_and_ends(&mut self) -> Test {
        loop {
            self.send_what_the_credit_allows().await?;
            if self.sent == ITEMS {
                break;
            }
            let told = next_frame(&mut self.session).await?;
            self.take(vec![told]);
        }
        self.session
            .send(result_frame(&self.attempt, "INV-DONE"))
            .await?;
        Ok(())
    }
}

impl Backend {
    /// What the Backend holds of the channel the Responder writes: the last item appended and the last the
    /// Responder was granted.
    async fn appended_and_granted(&self) -> Result<(u64, u64), Box<dyn Error>> {
        let id = self.call_id.to_string();
        let appended = self.cluster.redis.call_field(&id, "s:down:last").await?;
        let granted = self.cluster.redis.call_field(&id, "s:down:gseq").await?;
        Ok((appended.parse().unwrap_or(0), granted.parse().unwrap_or(0)))
    }

    /// The invariant of the window: what the Backend took from the Responder, minus what the reader has read, is
    /// at most the window and what the connection holds between them. `read` is taken before the Backend is
    /// asked, and only the reader changes it, so nothing the Backend took since can be a read the count misses.
    async fn assert_within_the_window(&self, read: u64, when: &str) -> Test {
        let (appended, granted) = self.appended_and_granted().await?;
        assert!(
            appended <= granted,
            "{when}: the Backend took an item beyond the credit: {appended} appended, {granted} granted"
        );
        assert!(
            appended.saturating_sub(read) <= u64::from(WINDOW_ITEMS) + self.in_transit,
            "{when}: {appended} items appended and {read} read is more than a window of {WINDOW_ITEMS} and {} in transit",
            self.in_transit
        );
        Ok(())
    }
}

/// The mutation that fails it: an item is granted back to the Responder with no relation to the reader, so the
/// Responder is not held at the window and sends items it was never credited for. A credit given as the item is
/// written into the event channel, and not as the body is polled past it, is not told apart here.
#[tokio::test(flavor = "multi_thread")]
async fn a_reader_that_reads_nothing_holds_the_backend_to_the_window_and_leaving_cancels_the_call()
-> Test {
    Box::pin(
        a_reader_that_reads_nothing_holds_the_backend_and_leaving_cancels_the_call(READER_WINDOW),
    )
    .await
}

async fn a_reader_that_reads_nothing_holds_the_backend_and_leaving_cancels_the_call(
    window: u32,
) -> Test {
    let mut slow = SlowReader::open_with_window(window).await?;

    bounded(
        "the Responder waiting for credit",
        GRACE,
        slow.until_the_responder_waits_for_credit(),
    )
    .await??;

    assert_eq!(slow.reader.items_read, 0);
    assert!(
        slow.responder.sent < ITEMS,
        "the Responder was held back with {} of its {ITEMS} items still to send",
        ITEMS - slow.responder.sent
    );
    assert!(
        slow.responder.sent >= WINDOW_ITEMS,
        "the Responder wrote at least the window it was granted"
    );
    slow.backend
        .assert_within_the_window(0, "while the Responder waits for credit")
        .await?;

    let SlowReader {
        responder:
            Responder {
                mut session,
                attempt,
                ..
            },
        reader,
        backend: _backend,
    } = slow;
    drop(reader);
    let cancel = loop {
        if let session_server_frame::Frame::Cancel(cancel) = next_frame(&mut session).await? {
            break cancel;
        }
    };
    let end = loop {
        if let session_server_frame::Frame::StreamEnd(end) = next_frame(&mut session).await? {
            break end;
        }
    };
    session
        .send(frame(session_client_frame::Frame::Result(WireResult {
            r#ref: Some(attempt.clone()),
            result: Some(wire_result::Result::Cancelled(CancelAck {})),
        })))
        .await?;

    assert_eq!(cancel.reason, "CALLER_DETACHED");
    assert_eq!(end.r#ref, Some(attempt));
    let outcome = end.outcome.ok_or("the end of the stream has no outcome")?;
    assert_eq!(
        (outcome.code(), outcome.detail_code.as_str()),
        (OutcomeCode::Cancelled, "CALLER_DETACHED")
    );
    Ok(())
}

/// The mutation that fails it: credit is given back for items the reader has not taken, so the Backend takes more
/// than the window and the events in transit past what the reader has read. A credit given one step early, as the
/// event is written into the channel, stays within that bound; the unit test of the event writer fails it.
#[tokio::test(flavor = "multi_thread")]
async fn a_reader_that_reads_one_event_at_a_time_is_sent_every_item_in_order_with_the_backend_within_the_window()
-> Test {
    Box::pin(a_reader_reads_one_event_at_a_time_and_is_sent_every_item_in_order(READER_WINDOW))
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_with_the_smallest_window_that_reads_nothing_holds_the_backend_to_the_window_of_the_op_and_leaving_cancels_the_call()
-> Test {
    Box::pin(
        a_reader_that_reads_nothing_holds_the_backend_and_leaving_cancels_the_call(SMALLEST_WINDOW),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_with_the_smallest_window_is_sent_every_item_in_order_with_the_backend_within_the_window_and_one_event()
-> Test {
    Box::pin(a_reader_reads_one_event_at_a_time_and_is_sent_every_item_in_order(SMALLEST_WINDOW))
        .await
}

async fn a_reader_reads_one_event_at_a_time_and_is_sent_every_item_in_order(window: u32) -> Test {
    let mut slow = SlowReader::open_with_window(window).await?;
    bounded(
        "the Responder waiting for credit",
        GRACE,
        slow.until_the_responder_waits_for_credit(),
    )
    .await??;
    assert!(
        slow.responder.sent < ITEMS,
        "the reader held the Responder back"
    );
    let SlowReader {
        backend,
        mut responder,
        mut reader,
    } = slow;

    let writing = responder.writes_every_item_and_ends();
    let reading = async {
        let mut items = Vec::new();
        while let Some(event) = reader.next_event().await? {
            if event.starts_with("id: ") {
                items.push(event);
            }
            backend
                .assert_within_the_window(reader.items_read, "while the reader reads")
                .await?;
        }
        Ok::<_, Box<dyn Error>>(items)
    };
    let (written, items) = bounded("the stream read to its end", GRACE * 3, async {
        tokio::join!(writing, reading)
    })
    .await?;
    written?;

    let expected: Vec<String> = (1..=ITEMS).map(the_event_of_an_item).collect();
    assert_eq!(
        items?, expected,
        "every item reaches the reader, in order, once the reader reads"
    );
    Ok(())
}
