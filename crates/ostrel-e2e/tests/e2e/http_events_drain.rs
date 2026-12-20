//! Acceptance clause 7 of milestone M5: a node that drains tells every event stream that follows a call it holds
//! to reconnect, answers what waits on a call it holds, and loses no async call: the calls go on running on the
//! Responder and every result is read afterwards through another node.

use std::collections::BTreeMap;

use ostrel_contract_fixtures::forms_contract::{Bookings, pb};
use ostrel_core::armed_waits::{HTTP_HOLD_LABEL, HTTP_KEEPALIVE_LABEL, instance_label};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_gateway_proto::ostrel::gateway::v1::{AttemptRef, session_server_frame};
use prost::Message as _;
use serde_json::json;

use crate::http_support::{
    HoldingResponder, HttpAnswer, JSON, Request, SERVED_OPS, SYNC_WAIT_NO_DELAY_REACHES, Web, at,
    booking_json, client_token, cluster_of_forms_on, web_url_of,
};
use crate::support::{Test, on_a_manual_clock, with_tokens_out_of_reach_of_the_clock};

const DRAINING: usize = 0;
const SURVIVING: usize = 1;

/// The bookings of the three calls the node holds when it drains: one a synchronous request waits for, one
/// that was accepted asynchronously and is followed twice, once by a long-poll and once by an event stream, and
/// one a request that asked for an event stream waits for.
const WAITED_FOR: &str = "b-waited-for";
const FOLLOWED: &str = "b-followed";
const STREAMED: &str = "b-streamed";

/// The attempt each booking was handed to the Responder as.
async fn attempts_of_the_calls(
    responder: &mut HoldingResponder,
) -> Result<BTreeMap<String, AttemptRef>, Box<dyn std::error::Error>> {
    let mut attempts = BTreeMap::new();
    for _ in 0..3 {
        let invocation = responder.invocation().await?;
        let booking = pb::Booking::decode(invocation.payload.as_deref().unwrap_or_default())?;
        attempts.insert(
            booking.booking_id,
            invocation.r#ref.ok_or("the invocation names no attempt")?,
        );
    }
    Ok(attempts)
}

/// What the clients of the draining node were answered.
struct Answers {
    waited_for: HttpAnswer,
    streamed: HttpAnswer,
    accepted: HttpAnswer,
    long_poll: HttpAnswer,
    events: HttpAnswer,
    attempts: BTreeMap<String, AttemptRef>,
}

impl Answers {
    fn call_of(&self, booking: &str) -> &str {
        self.attempts
            .get(booking)
            .map_or("", |attempt| attempt.call_id.as_str())
    }
}

/// Calls of the three kinds that wait on the node, held by a Responder of the other node, and the drain of the
/// node once every one of them waits.
async fn drain_while_every_kind_of_follower_waits(
    cluster: &Cluster,
    responder: &mut HoldingResponder,
    token: &str,
) -> Result<Answers, Box<dyn std::error::Error>> {
    let draining = web_url_of(cluster, DRAINING)?;
    let hold = format!("{draining}/v1/ops/{}", Bookings::HOLD);
    let waited_for = Request::post(&hold)
        .bearer(token)
        .body(JSON, booking_json(WAITED_FOR).into_bytes())
        .send();
    let streamed = Request::post(&hold)
        .bearer(token)
        .header("accept", "text/event-stream")
        .body(JSON, booking_json(STREAMED).into_bytes())
        .send();
    let followed = async {
        let accepted = Request::post(&hold)
            .bearer(token)
            .header("prefer", "respond-async")
            .body(JSON, booking_json(FOLLOWED).into_bytes())
            .send()
            .await?;
        let call = format!("{draining}/v1/calls/{}", accepted.call_id()?);
        let long_poll = Request::get(&call)
            .bearer(token)
            .header("prefer", "wait=60")
            .send();
        let events = Request::get(&format!("{call}/events"))
            .bearer(token)
            .header("accept", "text/event-stream")
            .send();
        let (long_poll, events) = tokio::try_join!(long_poll, events)?;
        Ok::<_, Box<dyn std::error::Error>>((accepted, long_poll, events))
    };
    let drain_once_every_follower_waits = async {
        let attempts = attempts_of_the_calls(responder).await?;
        let waits = |label: &str, booking: &str| {
            let call = attempts
                .get(booking)
                .map_or_else(String::new, |attempt| attempt.call_id.clone());
            (instance_label(label, &call), call)
        };
        for (label, booking) in [
            (HTTP_HOLD_LABEL, WAITED_FOR),
            (HTTP_HOLD_LABEL, FOLLOWED),
            (HTTP_KEEPALIVE_LABEL, FOLLOWED),
            (HTTP_KEEPALIVE_LABEL, STREAMED),
        ] {
            cluster
                .until_exactly_instances_asleep(DRAINING, &waits(label, booking).0, 1)
                .await?;
        }
        cluster.node(DRAINING).terminate()?;
        Ok::<_, Box<dyn std::error::Error>>(attempts)
    };

    let (waited_for, streamed, (accepted, long_poll, events), attempts) = Box::pin(bounded(
        "the answers of a draining node",
        GRACE * 3,
        async {
            tokio::try_join!(
                waited_for,
                streamed,
                followed,
                drain_once_every_follower_waits
            )
        },
    ))
    .await??;
    Ok(Answers {
        waited_for,
        streamed,
        accepted,
        long_poll,
        events,
        attempts,
    })
}

fn assert_what_waited_was_answered(answers: &Answers) -> Test {
    let Answers {
        waited_for,
        streamed,
        accepted,
        long_poll,
        events,
        ..
    } = answers;
    assert_eq!(waited_for.status, 202, "{waited_for:?}");
    assert_eq!(
        waited_for.header("location"),
        Some(format!("/v1/calls/{}", answers.call_of(WAITED_FOR)).as_str())
    );
    assert_eq!(
        waited_for.json()?,
        json!({"callId": answers.call_of(WAITED_FOR)}),
        "a synchronous request the drain found waiting is answered as one that waited too long"
    );
    assert_eq!(accepted.status, 202, "{accepted:?}");
    assert_eq!(accepted.call_id()?, answers.call_of(FOLLOWED));
    assert_eq!(long_poll.status, 200, "{long_poll:?}");
    assert_eq!(
        at(&long_poll.json()?, "/state"),
        "RUNNING",
        "a long-poll the drain found waiting is answered with the call as it was read"
    );
    for (name, answer, call_id) in [
        (
            "the event stream of an accepted call",
            events,
            answers.call_of(FOLLOWED),
        ),
        (
            "the event stream of an invoke",
            streamed,
            answers.call_of(STREAMED),
        ),
    ] {
        assert_eq!(answer.status, 200, "{name}: {answer:?}");
        assert_eq!(answer.header("content-type"), Some("text/event-stream"));
        let body = String::from_utf8(answer.body.clone())?;
        assert!(body.contains(call_id), "{name}: {body}");
        assert!(
            body.ends_with(&format!(
                "event: reconnect\ndata: {{\"callId\":\"{call_id}\"}}\n\n"
            )),
            "{name} ends with a reconnect that names its call: {body}"
        );
    }
    Ok(())
}

/// The mutation that fails it: the drain cancels the calls it moves its followers off, so the Responder is told
/// to stop; and the one that ends an answer without its reconnect, which leaves the stream without it.
#[tokio::test(flavor = "multi_thread")]
async fn a_draining_node_tells_every_event_follower_to_reconnect_and_loses_no_async_call() -> Test {
    let web = Web::of_clients().waiting(SYNC_WAIT_NO_DELAY_REACHES);
    let mut cluster = cluster_of_forms_on(
        &web,
        with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(2)),
    )
    .await?;
    let mut responder = HoldingResponder::serving_on(&cluster, SURVIVING, &SERVED_OPS, 3).await?;
    let surviving = web_url_of(&cluster, SURVIVING)?;
    let token = client_token(&cluster).await?;

    let answers =
        drain_while_every_kind_of_follower_waits(&cluster, &mut responder, &token).await?;

    assert_what_waited_was_answered(&answers)?;
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster
        .nodes
        .get_mut(DRAINING)
        .ok_or("the draining node is no node")?
        .exited_within(drain_timeout + GRACE)
        .await?;
    assert_eq!(
        exit.code(),
        Some(0),
        "the node finished its drain with the clock short of its timeout, and cut nothing"
    );
    let told_the_responder = responder.frames_so_far().await?;
    assert!(
        !told_the_responder
            .iter()
            .any(|frame| matches!(frame, session_server_frame::Frame::Cancel(_))),
        "nothing was cancelled by the drain: {told_the_responder:?}"
    );
    for booking in [WAITED_FOR, FOLLOWED, STREAMED] {
        let running = Request::get(&format!(
            "{surviving}/v1/calls/{}",
            answers.call_of(booking)
        ))
        .bearer(&token)
        .send()
        .await?;
        assert_eq!(running.status, 200, "{booking}: {running:?}");
        let running = running.json()?;
        assert_eq!(at(&running, "/state"), "RUNNING", "{booking}");
        assert_eq!(
            at(&running, "/cancelRequested"),
            &json!(false),
            "{booking}: the node that drained cancelled nothing, read from the Backend after it exited"
        );
    }
    for (booking, attempt) in &answers.attempts {
        responder
            .confirm(
                attempt,
                booking,
                &format!("confirmed after the drain: {booking}"),
            )
            .await?;
    }
    for booking in [WAITED_FOR, FOLLOWED, STREAMED] {
        let finished = bounded(
            "the result of a call the drain left running",
            GRACE,
            Request::get(&format!(
                "{surviving}/v1/calls/{}",
                answers.call_of(booking)
            ))
            .bearer(&token)
            .header("prefer", "wait=60")
            .send(),
        )
        .await??;
        assert_eq!(finished.status, 200, "{booking}: {finished:?}");
        assert_eq!(finished.header("ostrel-outcome"), Some("OK"), "{booking}");
        let document = finished.json()?;
        assert_eq!(at(&document, "/state"), "COMPLETED", "{booking}");
        assert_eq!(
            at(&document, "/result"),
            &json!({"bookingId": booking, "note": format!("confirmed after the drain: {booking}")}),
            "{booking}: the call a drain left is finished and read through another node"
        );
    }
    Ok(())
}
