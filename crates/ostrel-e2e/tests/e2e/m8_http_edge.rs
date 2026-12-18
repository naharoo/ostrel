//! The caps of the HTTP edge over a real connection: a user past `http.max_event_streams_per_user` is told 429
//! with a `Retry-After` of one second for the event stream it asked for, while the streams it holds go on; a body
//! trickled past `http.body_read_timeout` is refused when the node's clock reaches the timeout.

use std::time::Duration;

use ostrel_contract_fixtures::forms_contract::Bookings;
use ostrel_core::armed_waits::BODY_READ_LABEL;
use ostrel_e2e::wait::{GRACE, bounded};
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::http_support::{
    HoldingResponder, JSON, Request, SERVED_OPS, Web, at, booking_json, client_token,
    cluster_of_forms, cluster_of_forms_on, web_url,
};
use crate::support::{Test, on_a_manual_clock, with_tokens_out_of_reach_of_the_clock};

const EVENT_STREAM: &str = "text/event-stream";

#[tokio::test(flavor = "multi_thread")]
async fn an_event_stream_past_the_cap_of_the_user_is_told_429_with_a_retry_after_and_the_stream_held_goes_on()
-> Test {
    let cluster = cluster_of_forms(&Web::of_clients().capping_event_streams_to(1)).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 4).await?;
    let op_url = format!("{}/v1/ops/{}", web_url(&cluster)?, Bookings::HOLD);
    let token = client_token(&cluster).await?;
    let stream = |booking: &str| {
        Request::post(&op_url)
            .bearer(&token)
            .header("accept", EVENT_STREAM)
            .body(JSON, booking_json(booking).into_bytes())
            .send()
    };
    let held = stream("held");

    let driving = async {
        let invocation = responder.invocation().await?;
        let attempt = invocation.r#ref.ok_or("the invocation names no attempt")?;
        let refused = stream("past-the-cap").await?;
        responder.confirm(&attempt, "held", "done").await?;
        Ok::<_, Box<dyn std::error::Error>>(refused)
    };
    let (held, refused) = Box::pin(bounded("the two streams", GRACE * 3, async {
        tokio::try_join!(held, driving)
    }))
    .await??;

    assert_eq!(refused.status, 429, "{refused:?}");
    assert_eq!(refused.header("retry-after"), Some("1"));
    let problem = refused.json()?;
    assert_eq!(
        (
            at(&problem, "/status"),
            at(&problem, "/outcome/code"),
            at(&problem, "/outcome/executed"),
            at(&problem, "/retryAfterMs"),
        ),
        (&json!(429), &json!("THROTTLED"), &json!("NO"), &json!(1000)),
        "{problem}"
    );
    assert_eq!(held.status, 200, "{held:?}");
    assert_eq!(held.header("content-type"), Some(EVENT_STREAM));
    let body = String::from_utf8(held.body.clone())?;
    let (_, after_the_final) = body
        .split_once("event: final\ndata: ")
        .ok_or_else(|| format!("the held stream never told its final event: {body}"))?;
    let final_event: serde_json::Value = serde_json::from_str(
        after_the_final
            .split_once("\n\n")
            .ok_or_else(|| format!("the final event of the held stream is not ended: {body}"))?
            .0,
    )?;
    assert_eq!(at(&final_event, "/outcome/code"), &json!("OK"), "{body}");
    assert_eq!(
        at(&final_event, "/result"),
        &json!({"bookingId": "held", "note": "done"}),
        "the stream held, whose slot the refused request never took, tells the result the Responder confirmed"
    );
    Ok(())
}

const BODY_READ_TIMEOUT: Duration = Duration::from_secs(30);
const A_MILLISECOND: Duration = Duration::from_millis(1);

/// A booking request whose body is sent in two parts: the connection holds the head and the first part, and the
/// rest is what a scenario sends, or never sends.
struct Trickled {
    connection: TcpStream,
    unsent: Vec<u8>,
}

async fn trickling_a_booking(
    cluster: &ostrel_e2e::cluster::Cluster,
    extra_header: &str,
) -> Result<Trickled, Box<dyn std::error::Error>> {
    let token = client_token(cluster).await?;
    let url = web_url(cluster)?;
    let address = url.trim_start_matches("http://");
    let body = booking_json("trickled").into_bytes();
    let (sent, unsent) = body.split_at(body.len() / 2);
    assert!(!unsent.is_empty(), "the request has a body left to send");
    let head = format!(
        "POST /v1/ops/{} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_header}Connection: close\r\n\r\n",
        Bookings::HOLD,
        body.len()
    );
    let mut connection = TcpStream::connect(address).await?;
    connection.write_all(head.as_bytes()).await?;
    connection.write_all(sent).await?;
    Ok(Trickled {
        connection,
        unsent: unsent.to_vec(),
    })
}

/// The answer the node gave on `connection` once it ended it, split into its head and its body.
async fn answered(
    connection: &mut TcpStream,
) -> Result<(String, String), Box<dyn std::error::Error>> {
    let mut answer = Vec::new();
    bounded("the answer to the trickled body", GRACE, async {
        connection.read_to_end(&mut answer).await
    })
    .await??;
    let answer = String::from_utf8(answer)?;
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("the answer has no end of its head: {answer:?}"))?;
    Ok((head.to_owned(), body.trim().to_owned()))
}

/// The mutation that fails it: the composition root hands the edge its own default of `body_read_timeout` where
/// the listener sets one, so the node stays asleep at the move that reaches the listener's timeout, and the
/// answer never comes.
#[tokio::test(flavor = "multi_thread")]
async fn a_body_trickled_past_the_body_read_timeout_is_refused_when_the_clock_of_the_node_reaches_it()
-> Test {
    let web = Web::of_clients().reading_bodies_for("30s");
    let cluster = cluster_of_forms_on(
        &web,
        with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1)),
    )
    .await?;
    let mut trickled = trickling_a_booking(&cluster, "").await?;

    let generation = cluster.until_asleep(0, BODY_READ_LABEL).await?;
    cluster
        .advance_clock(BODY_READ_TIMEOUT.saturating_sub(A_MILLISECOND))
        .await?;
    assert_eq!(
        cluster.until_asleep(0, BODY_READ_LABEL).await?,
        generation,
        "a move one millisecond short of the timeout leaves the body read asleep on the same sleep"
    );
    cluster.advance_clock(A_MILLISECOND).await?;

    let (head, problem) = answered(&mut trickled.connection).await?;
    assert!(head.starts_with("HTTP/1.1 400 "), "{head}");
    let problem: serde_json::Value = serde_json::from_str(&problem)?;
    assert_eq!(
        (
            at(&problem, "/status"),
            at(&problem, "/outcome/rejectReason"),
            at(&problem, "/outcome/executed"),
            at(&problem, "/detail"),
        ),
        (
            &json!(400),
            &json!("INVALID_ARGUMENT"),
            &json!("NO"),
            &json!("the request body did not arrive within the body read timeout of the listener")
        ),
        "{problem}"
    );
    Ok(())
}

/// The mutation that fails it: the timeout is read as shorter than the listener sets, so the node refuses the body
/// at the move that stops one millisecond short of the timeout, before the rest of it arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_body_completed_one_millisecond_before_the_body_read_timeout_is_admitted() -> Test {
    let web = Web::of_clients().reading_bodies_for("30s");
    let cluster = cluster_of_forms_on(
        &web,
        with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1)),
    )
    .await?;
    let mut trickled = trickling_a_booking(&cluster, "Prefer: respond-async\r\n").await?;

    cluster.until_asleep(0, BODY_READ_LABEL).await?;
    cluster
        .advance_clock(BODY_READ_TIMEOUT.saturating_sub(A_MILLISECOND))
        .await?;
    cluster.until_asleep(0, BODY_READ_LABEL).await?;
    trickled.connection.write_all(&trickled.unsent).await?;

    let (head, accepted) = answered(&mut trickled.connection).await?;
    assert!(head.starts_with("HTTP/1.1 202 "), "{head}\n{accepted}");
    Ok(())
}
