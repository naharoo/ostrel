//! The fifth milestone, end to end: a node with an `http` listener serves callers that hold no gRPC client at
//! all, and the same call is one call whichever way it is made.
//!
//! Run it with `just demo`, which runs it after the fourth milestone's demo. It starts a Redis container and
//! one `ostrel serve` process whose listeners are `internal`, the gRPC data listener, and `web`, an HTTP
//! listener that requires a client token. A Responder written frame by frame serves the forms contract's
//! `Book` and `Hold` and the billing contract's `Watch`, a request-stream, on `internal`; then:
//!
//! 1. a synchronous JSON call over HTTP is answered with its result and the headers that name its call and
//!    outcome;
//! 2. a call that asks to be answered asynchronously is answered `202` with the `Location` of its call, and a
//!    long-poll of that location returns the finished call;
//! 3. a request-stream called with `Accept: text/event-stream` is told as `accepted`, one `item` event for each
//!    item the Responder writes, and `final`;
//! 4. one idempotent `Book` called over gRPC and over HTTP JSON under one key is one call: the HTTP caller
//!    attaches to the call of the gRPC caller and both are told its one result.

use std::error::Error;

use ostrel_contract_fixtures::billing_contract;
use ostrel_contract_fixtures::forms_contract::{self, Bookings, pb};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::http_client::{HttpAnswer, JSON, Request, at, booking, booking_json};
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header, hello_listing};
use ostrel_e2e::wait::GRACE;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted, AttemptRef, CallHeader, ExchangePattern, GrantInvocations, Invocation,
    InvokeClientFrame, InvokeServerFrame, OutcomeCode, Register, Result as WireResult,
    SessionClientFrame, SessionItem, SessionServerFrame, invoke_client_frame, invoke_server_frame,
    result as wire_result, session_client_frame, session_server_frame,
};
use prost::Message as _;
use serde_json::Value;

type Session = RawStream<SessionClientFrame, SessionServerFrame>;
type Call = RawStream<InvokeClientFrame, InvokeServerFrame>;

const WEB: &str = "web";
const BILLING_PACKAGE: &str = "acme.billing.v1";
const WATCH: &str = "acme.billing.v1.Invoices/Watch";
const RESPONDER_CAPABILITIES: [&str; 4] = ["drain_ack", "progress", "resume", "streams"];
/// The forms contract exposes `Audit` on the label `private`, which a contract is pushed only where a listener
/// serves it.
const PRIVATE_LISTENER: &str =
    "  - name: private\n    kind: grpc\n    bind: 127.0.0.1:0\n    expose: [private]";
const KEY: &str = "demo-booking-key";

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    say("starting Redis and one node with a gRPC and an HTTP listener");
    let cluster = started_cluster().await?;
    let node = cluster.node(0);
    let web = node
        .listener_endpoint(WEB, "http")
        .ok_or("the node did not say which port it took for `web`")?;
    let grpc = cluster.raw_client(0).await?;
    let token = grpc.token().to_owned();

    say("registering a Responder of the forms and the billing contracts on `internal`");
    let mut responder = Responder::serving(&grpc).await?;

    a_synchronous_call(&web, &token, &mut responder).await?;
    an_asynchronous_call(&web, &token, &mut responder).await?;
    a_request_stream(&web, &token, &mut responder).await?;
    one_call_over_both(&web, &token, &grpc, &mut responder).await?;
    say("done");
    Ok(())
}

async fn a_synchronous_call(
    web: &str,
    token: &str,
    responder: &mut Responder,
) -> Result<(), Box<dyn Error>> {
    say("1. a synchronous JSON call: POST /v1/ops/Bookings/Book");
    let (answer, ()) = tokio::try_join!(
        Request::post(&format!("{web}/v1/ops/{}", Bookings::BOOK))
            .bearer(token)
            .body(JSON, booking_json("b-1").into_bytes())
            .send(),
        responder.confirms_the_next_call("b-1", "booked"),
    )?;
    say(&format!("  answered HTTP {}", answer.status));
    say(&format!(
        "  Ostrel-Outcome: {}",
        answer.header("ostrel-outcome").unwrap_or("absent")
    ));
    say(&format!(
        "  Ostrel-Call-Id names the call: {}",
        answer.header("ostrel-call-id").is_some()
    ));
    say(&format!("  result: {}", answer.json()?));

    Ok(())
}

async fn an_asynchronous_call(
    web: &str,
    token: &str,
    responder: &mut Responder,
) -> Result<(), Box<dyn Error>> {
    say("2. an asynchronous call: Prefer: respond-async, then a long-poll of its Location");
    let accepted = Request::post(&format!("{web}/v1/ops/{}", Bookings::HOLD))
        .bearer(token)
        .header("prefer", "respond-async")
        .body(JSON, booking_json("b-2").into_bytes())
        .send()
        .await?;
    let location = accepted
        .header("location")
        .ok_or("the call was not answered with a Location")?
        .to_owned();
    say(&format!("  answered HTTP {}", accepted.status));
    say(&format!(
        "  Location is the resource of the call: {}",
        location == format!("/v1/calls/{}", accepted.call_id()?)
    ));
    let (finished, ()) = tokio::try_join!(
        Request::get(&format!("{web}{location}"))
            .bearer(token)
            .header("prefer", "wait=60")
            .send(),
        responder.confirms_the_next_call("b-2", "held"),
    )?;
    say(&format!(
        "  the long-poll was answered HTTP {}",
        finished.status
    ));
    say_document(&finished)?;

    Ok(())
}

async fn a_request_stream(
    web: &str,
    token: &str,
    responder: &mut Responder,
) -> Result<(), Box<dyn Error>> {
    say("3. a request-stream: POST /v1/ops/Invoices/Watch with Accept: text/event-stream");
    let (stream, ()) = tokio::try_join!(
        Request::post(&format!("{web}/v1/ops/{WATCH}"))
            .bearer(token)
            .header("accept", "text/event-stream")
            .body(JSON, br#"{"orderId":"one"}"#.to_vec())
            .send(),
        responder.writes_two_invoices(),
    )?;
    say(&format!("  answered HTTP {}", stream.status));
    for event in events(&stream)? {
        say(&format!("  {event}"));
    }

    Ok(())
}

async fn one_call_over_both(
    web: &str,
    token: &str,
    grpc: &RawClient,
    responder: &mut Responder,
) -> Result<(), Box<dyn Error>> {
    say("4. one idempotent Bookings/Book over gRPC and over HTTP JSON");
    let mut over_grpc = grpc.invoke();
    over_grpc
        .send(header_frame(CallHeader {
            idempotency_key: KEY.to_owned(),
            ..call_header(Bookings::BOOK, booking("b-3").encode_to_vec())
        }))
        .await?;
    let first = accepted_of(&mut over_grpc).await?;
    let attempt = responder.invocation().await?.attempt()?;
    let attached = Request::post(&format!("{web}/v1/ops/{}", Bookings::BOOK))
        .bearer(token)
        .header("idempotency-key", KEY)
        .header("prefer", "respond-async")
        .body(JSON, booking_json("b-3").into_bytes())
        .send()
        .await?;
    say(&format!(
        "  the gRPC call was accepted as a new call: {}",
        !first.attached
    ));
    say(&format!(
        "  the HTTP call was answered HTTP {} and attached to the call of the gRPC caller: {}",
        attached.status,
        attached.call_id()? == first.call_id
    ));
    responder.confirm(&attempt, "b-3", "booked once").await?;
    let told = final_of(&mut over_grpc).await?;
    say(&format!(
        "  the gRPC caller is told {:?}: {}",
        told.code, told.note
    ));
    let location = attached
        .header("location")
        .ok_or("the attached call was not answered with a Location")?;
    let read = Request::get(&format!("{web}{location}"))
        .bearer(token)
        .header("prefer", "wait=60")
        .send()
        .await?;
    say("  the HTTP caller reads the same call:");
    say_document(&read)?;
    Ok(())
}

async fn started_cluster() -> Result<Cluster, Box<dyn Error>> {
    let target = std::env::current_exe()?
        .parent()
        .and_then(std::path::Path::parent)
        .ok_or("the demo does not run from a target directory")?
        .to_path_buf();
    let binary = |name: &str| -> Result<String, Box<dyn Error>> {
        target
            .join(name)
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| "a path is not text".into())
    };
    let mut options = ClusterOptions::new(
        &binary("ostrel-e2e-node")?,
        &binary("ostrel-e2e-responder")?,
        1,
    );
    options.extra = Extra {
        more_listeners: vec![
            format!(
                "  - name: {WEB}\n    kind: http\n    bind: 127.0.0.1:0\n    require_client_auth: true\n    http:\n      max_sync_wait: 1h"
            ),
            PRIVATE_LISTENER.to_owned(),
        ],
        ..Extra::default()
    };
    let cluster = Cluster::start(options).await?;
    say("pushing the contracts through node 0");
    let watching = watching_contract()?;
    for (package, descriptor_set) in [
        (forms_contract::PACKAGE, forms_contract::DESCRIPTOR_SET),
        (BILLING_PACKAGE, watching.descriptor_set.as_slice()),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        say(&format!("  {package}: HTTP {}", pushed.status));
    }
    Ok(cluster)
}

/// The billing contract with `Watch`, a request-stream.
fn watching_contract() -> Result<Contract, Box<dyn Error>> {
    Ok(
        Contract::of(billing_contract::DESCRIPTOR_SET)?.with_rpc_of_pattern(
            "Invoices",
            "Watch",
            ExchangePattern::RequestStream,
        )?,
    )
}

/// What the gRPC caller is told of its call.
struct Told {
    code: OutcomeCode,
    note: String,
}

/// A Responder written frame by frame: one Session holding a registration of the forms contract and one of
/// `Watch`.
struct Responder {
    session: Session,
}

impl Responder {
    async fn serving(raw: &RawClient) -> Result<Self, Box<dyn Error>> {
        let mut session = raw.session();
        session.send(hello_listing(&RESPONDER_CAPABILITIES)).await?;
        loop {
            match session.next(GRACE).await?.and_then(|frame| frame.frame) {
                Some(session_server_frame::Frame::Welcome(_)) => break,
                Some(_other) => {}
                None => return Err("the session ended before it was welcomed".into()),
            }
        }
        let watching = watching_contract()?;
        for registration in [
            Register {
                reg_ref: "forms".to_owned(),
                group: "forms".to_owned(),
                ops: vec![Bookings::BOOK.to_owned(), Bookings::HOLD.to_owned()],
                capacity: 4,
                descriptor_set: forms_contract::DESCRIPTOR_SET.to_vec(),
                descriptor_hash: forms_contract::CONTENT_HASH.to_owned(),
                ..Register::default()
            },
            Register {
                reg_ref: "watch".to_owned(),
                group: "billing".to_owned(),
                ops: vec![WATCH.to_owned()],
                capacity: 1,
                descriptor_set: watching.descriptor_set.clone(),
                descriptor_hash: watching.content_hash.clone(),
                ..Register::default()
            },
        ] {
            let capacity = registration.capacity;
            let reg_id = register(&mut session, registration).await?;
            session
                .send(SessionClientFrame {
                    frame: Some(session_client_frame::Frame::Grant(GrantInvocations {
                        reg_id,
                        n: capacity,
                    })),
                })
                .await?;
        }
        Ok(Self { session })
    }

    async fn invocation(&mut self) -> Result<Invocation, Box<dyn Error>> {
        loop {
            match self
                .session
                .next(GRACE)
                .await?
                .and_then(|frame| frame.frame)
            {
                Some(session_server_frame::Frame::Invocation(invocation)) => return Ok(invocation),
                Some(_other) => {}
                None => return Err("the session ended before an invocation".into()),
            }
        }
    }

    async fn confirm(
        &mut self,
        attempt: &AttemptRef,
        booking_id: &str,
        note: &str,
    ) -> Result<(), Box<dyn Error>> {
        self.send_result(
            attempt,
            pb::Confirmation {
                booking_id: booking_id.to_owned(),
                note: note.to_owned(),
            }
            .encode_to_vec(),
        )
        .await
    }

    /// Answers the next call it is handed, which must be the booking `booking_id`, with a confirmation.
    async fn confirms_the_next_call(
        &mut self,
        booking_id: &str,
        note: &str,
    ) -> Result<(), Box<dyn Error>> {
        let invocation = self.invocation().await?;
        let told = pb::Booking::decode(invocation.payload.as_deref().unwrap_or_default())?;
        if told.booking_id != booking_id {
            return Err(
                format!("the Responder was handed the booking {:?}", told.booking_id).into(),
            );
        }
        self.confirm(&invocation.attempt()?, booking_id, note).await
    }

    /// Writes two invoices of the request-stream it is handed and ends it.
    async fn writes_two_invoices(&mut self) -> Result<(), Box<dyn Error>> {
        let invocation = self.invocation().await?;
        if invocation.initial_credits < 2 {
            return Err(format!(
                "the stream grants {} items, and the demo writes two",
                invocation.initial_credits
            )
            .into());
        }
        let attempt = invocation.attempt()?;
        for seq in 1..=2_u64 {
            self.session
                .send(SessionClientFrame {
                    frame: Some(session_client_frame::Frame::Item(SessionItem {
                        r#ref: Some(attempt.clone()),
                        seq,
                        payload: billing_contract::pb::Invoice {
                            number: format!("INV-{seq:03}"),
                        }
                        .encode_to_vec(),
                    })),
                })
                .await?;
        }
        self.send_result(
            &attempt,
            billing_contract::pb::Invoice {
                number: "INV-DONE".to_owned(),
            }
            .encode_to_vec(),
        )
        .await
    }

    async fn send_result(
        &mut self,
        attempt: &AttemptRef,
        payload: Vec<u8>,
    ) -> Result<(), Box<dyn Error>> {
        self.session
            .send(SessionClientFrame {
                frame: Some(session_client_frame::Frame::Result(WireResult {
                    r#ref: Some(attempt.clone()),
                    result: Some(wire_result::Result::Payload(payload)),
                })),
            })
            .await?;
        Ok(())
    }
}

trait Attempt {
    fn attempt(&self) -> Result<AttemptRef, Box<dyn Error>>;
}

impl Attempt for Invocation {
    fn attempt(&self) -> Result<AttemptRef, Box<dyn Error>> {
        self.r#ref
            .clone()
            .ok_or_else(|| "the invocation names no attempt".into())
    }
}

async fn register(session: &mut Session, registration: Register) -> Result<String, Box<dyn Error>> {
    session
        .send(SessionClientFrame {
            frame: Some(session_client_frame::Frame::Register(registration)),
        })
        .await?;
    loop {
        match session.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(session_server_frame::Frame::Registered(registered)) => {
                return Ok(registered.reg_id);
            }
            Some(session_server_frame::Frame::RegisterFailed(failed)) => {
                return Err(format!("the registration was refused: {failed:?}").into());
            }
            Some(_other) => {}
            None => return Err("the session ended before the registration was answered".into()),
        }
    }
}

fn header_frame(header: CallHeader) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    }
}

async fn accepted_of(call: &mut Call) -> Result<Accepted, Box<dyn Error>> {
    loop {
        match call.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(invoke_server_frame::Frame::Accepted(accepted)) => return Ok(accepted),
            Some(invoke_server_frame::Frame::Keepalive(_)) => {}
            other => {
                return Err(
                    format!("the call was answered {other:?} before it was accepted").into(),
                );
            }
        }
    }
}

/// The code and the note of the confirmation the call ends with.
async fn final_of(call: &mut Call) -> Result<Told, Box<dyn Error>> {
    loop {
        match call.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(invoke_server_frame::Frame::Final(done)) => {
                let outcome = done.outcome.ok_or("a final frame with no outcome")?;
                return Ok(Told {
                    code: outcome.code(),
                    note: pb::Confirmation::decode(done.payload.as_slice())?.note,
                });
            }
            Some(_other) => {}
            None => return Err("the call ended with no outcome".into()),
        }
    }
}

fn say_document(answer: &HttpAnswer) -> Result<(), Box<dyn Error>> {
    let document = answer.json()?;
    say(&format!("  state: {}", at(&document, "/state")));
    say(&format!("  result: {}", at(&document, "/result")));
    Ok(())
}

/// The events of an SSE body, each as the line the demo prints: the event, its `id` and its data where it
/// has them, with the call ids left out.
fn events(answer: &HttpAnswer) -> Result<Vec<String>, Box<dyn Error>> {
    let body = std::str::from_utf8(&answer.body)?;
    let mut told = Vec::new();
    for event in body.split("\n\n").filter(|event| !event.is_empty()) {
        let (mut id, mut name, mut data) = (None, "", "");
        for line in event.lines() {
            if let Some(value) = line.strip_prefix("id: ") {
                id = Some(value);
            } else if let Some(value) = line.strip_prefix("event: ") {
                name = value;
            } else if let Some(value) = line.strip_prefix("data: ") {
                data = value;
            }
        }
        told.push(match name {
            "item" => format!("item id {}: {data}", id.unwrap_or("none")),
            "final" => {
                let document: Value = serde_json::from_str(data)?;
                format!("final: {}", at(&document, "/outcome/code"))
            }
            other => other.to_owned(),
        });
    }
    Ok(told)
}

#[expect(
    clippy::print_stdout,
    reason = "a demo tells what it does on the standard output"
)]
fn say(line: &str) {
    println!("{line}");
}
