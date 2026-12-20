use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::post;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, Detach, InvokeClientFrame, InvokeServerFrame, invoke_client_frame,
};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tonic::{Code, Status};

use super::*;

fn detach() -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Detach(Detach {})),
    }
}

async fn next_request_frame(frames: &mut Frames<InvokeClientFrame>) -> Option<InvokeClientFrame> {
    std::future::poll_fn(|context| Pin::new(&mut *frames).poll_next(context)).await
}

#[tokio::test]
async fn frames_the_scenario_sends_are_written_in_the_order_it_sent_them() {
    let (sender, receiver) = mpsc::channel(4);
    let mut written = Frames(receiver);
    let header = InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(CallHeader {
            op: "acme.billing.v1.Invoices/Issue".to_owned(),
            ..CallHeader::default()
        })),
    };

    sender
        .send(header.clone())
        .await
        .expect("the stream takes a frame");
    sender
        .send(detach())
        .await
        .expect("the stream takes a frame");

    assert_eq!(next_request_frame(&mut written).await, Some(header));
    assert_eq!(next_request_frame(&mut written).await, Some(detach()));
}

#[tokio::test]
async fn the_request_stream_ends_when_the_scenario_closes_it() {
    let (sender, receiver) = mpsc::channel(4);
    let mut written: Frames<InvokeClientFrame> = Frames(receiver);

    drop(sender);

    assert_eq!(next_request_frame(&mut written).await, None);
}

#[tokio::test]
async fn a_frame_sent_after_the_stream_was_closed_is_refused() {
    let (sender, _receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (_answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);

    stream.close();
    let sent = stream.send(detach()).await;

    assert_eq!(
        sent.err().map(|error| error.to_string()),
        Some("the stream is closed".to_owned())
    );
}

#[tokio::test]
async fn a_frame_sent_to_a_stream_the_node_ended_is_refused() {
    let (sender, receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (_answer, answering) = oneshot::channel();
    let stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);

    drop(receiver);
    let sent = stream.send(detach()).await;

    assert_eq!(
        sent.err().map(|error| error.to_string()),
        Some("the stream is closed".to_owned())
    );
}

#[tokio::test]
async fn an_rpc_the_node_refuses_reports_the_status_it_refused_with() {
    let (sender, _receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);
    answer
        .send(Err(Status::unauthenticated("no token")))
        .expect("the stream is waiting");

    let next = stream.next(Duration::from_secs(5)).await;

    assert!(
        matches!(&next, Err(RawError::Status(status)) if status.code() == Code::Unauthenticated),
        "{next:?}"
    );
}

fn refused_unauthenticated() -> Status {
    Status::unauthenticated("the client access token is not valid")
}

#[tokio::test]
async fn a_refusal_the_node_made_before_the_frame_was_written_is_read_as_its_status() {
    let (sender, receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);
    answer
        .send(Err(refused_unauthenticated()))
        .expect("the stream is waiting");
    drop(receiver);
    let closed = stream.send(detach()).await;
    assert!(
        matches!(closed, Err(RawError::Closed)),
        "the order this test holds open: the frame meets an rpc that has ended: {closed:?}"
    );

    let refusal = stream
        .refusal_after_sending(detach(), Duration::from_secs(5))
        .await;

    let status = refusal.expect("the refusal is read though the frame could not be written");
    assert_eq!(
        (status.code(), status.message()),
        (
            Code::Unauthenticated,
            "the client access token is not valid"
        )
    );
}

#[tokio::test]
async fn a_refusal_the_node_made_after_the_frame_was_written_is_read_as_its_status() {
    let (sender, mut receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);
    answer
        .send(Err(refused_unauthenticated()))
        .expect("the stream is waiting");

    let refusal = stream
        .refusal_after_sending(detach(), Duration::from_secs(5))
        .await;

    let status = refusal.expect("the refusal is read");
    assert_eq!(
        (status.code(), status.message()),
        (
            Code::Unauthenticated,
            "the client access token is not valid"
        )
    );
    assert_eq!(receiver.recv().await, Some(detach()));
}

#[tokio::test]
async fn an_rpc_that_ends_without_a_status_is_no_refusal() {
    let (sender, _receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);
    drop(answer);

    let refusal = stream
        .refusal_after_sending(detach(), Duration::from_secs(5))
        .await;

    assert!(matches!(refusal, Err(RawError::Closed)), "{refusal:?}");
}

#[tokio::test(start_paused = true)]
async fn an_rpc_the_node_never_answers_is_no_refusal_and_stalls() {
    let (sender, _receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (_answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);

    let refusal = stream
        .refusal_after_sending(detach(), Duration::from_secs(3))
        .await;

    assert!(
        matches!(&refusal, Err(RawError::Stalled(stalled)) if stalled.what == "the next frame of the stream" && stalled.within == Duration::from_secs(3)),
        "{refusal:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_rpc_the_node_does_not_answer_stalls_naming_what_it_waited_for() {
    let (sender, _receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (_answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);

    let next = stream.next(Duration::from_secs(3)).await;

    assert!(
        matches!(&next, Err(RawError::Stalled(stalled)) if stalled.what == "the next frame of the stream" && stalled.within == Duration::from_secs(3)),
        "{next:?}"
    );
}

#[tokio::test]
async fn a_read_with_no_bound_of_its_own_reports_the_status_the_rpc_was_refused_with() {
    let (sender, _receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);
    answer
        .send(Err(refused_unauthenticated()))
        .expect("the stream is waiting");

    let next = stream.next_within_the_bound_of_the_caller().await;

    assert!(
        matches!(&next, Err(RawError::Status(status)) if status.code() == Code::Unauthenticated),
        "{next:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_read_with_no_bound_of_its_own_ends_only_when_the_caller_gives_up() {
    let (sender, _receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (_answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);

    let waited = tokio::time::timeout(
        Duration::from_hours(1),
        stream.next_within_the_bound_of_the_caller(),
    )
    .await;

    assert!(
        waited.is_err(),
        "a read that bounds itself would have stalled long before the caller's hour: {waited:?}"
    );
}

#[tokio::test]
async fn an_rpc_whose_answer_was_dropped_is_a_closed_stream() {
    let (sender, _receiver) = mpsc::channel::<InvokeClientFrame>(4);
    let (answer, answering) = oneshot::channel();
    let mut stream: RawStream<InvokeClientFrame, InvokeServerFrame> =
        RawStream::from_parts(sender, answering);
    drop(answer);

    let next = stream.next(Duration::from_secs(5)).await;

    assert!(matches!(next, Err(RawError::Closed)), "{next:?}");
}

type Forms = Arc<Mutex<Vec<Vec<(String, String)>>>>;

async fn token_endpoint(status: StatusCode, body: serde_json::Value) -> (String, Forms) {
    let forms: Forms = Arc::default();
    let seen = Arc::clone(&forms);
    let app = Router::new().route(
        "/oauth2/token",
        post(move |form: String| {
            let seen = Arc::clone(&seen);
            let body = body.clone();
            async move {
                let form = form
                    .split('&')
                    .filter_map(|pair| pair.split_once('='))
                    .map(|(name, value)| (name.to_owned(), value.to_owned()))
                    .collect();
                seen.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(form);
                (status, axum::Json(body))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move { drop(axum::serve(listener, app).await) });
    (format!("http://{address}"), forms)
}

#[tokio::test]
async fn the_client_asks_the_token_endpoint_for_the_client_credentials_grant() {
    let (endpoint, forms) = token_endpoint(
        StatusCode::OK,
        json!({"access_token": "tok-1", "token_type": "Bearer", "expires_in": 60}),
    )
    .await;

    let client = RawClient::connect(&endpoint, "e2e-client", "e2e-secret")
        .await
        .expect("the token endpoint answers a token");

    assert_eq!(client.token(), "tok-1");
    let forms = forms.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(
        forms.as_slice(),
        [vec![
            ("grant_type".to_owned(), "client_credentials".to_owned()),
            ("client_id".to_owned(), "e2e-client".to_owned()),
            ("client_secret".to_owned(), "e2e-secret".to_owned()),
        ]]
    );
}

#[tokio::test]
async fn a_token_endpoint_that_refuses_is_reported_with_its_status() {
    let (endpoint, _forms) =
        token_endpoint(StatusCode::UNAUTHORIZED, json!({"error": "invalid_client"})).await;

    let connected = RawClient::connect(&endpoint, "e2e-client", "wrong").await;

    assert_eq!(
        connected.err().map(|error| error.to_string()),
        Some(r#"the token endpoint answered 401: {"error":"invalid_client"}"#.to_owned())
    );
}

#[tokio::test]
async fn an_answer_that_holds_no_token_is_reported_as_unreadable() {
    let (endpoint, _forms) = token_endpoint(StatusCode::OK, json!({"expires_in": 60})).await;

    let connected = RawClient::connect(&endpoint, "e2e-client", "e2e-secret").await;

    assert!(
        matches!(connected, Err(RawError::TokenUnreadable(_))),
        "{:?}",
        connected.err()
    );
}

#[test]
fn an_endpoint_that_is_no_uri_is_refused() {
    let connected = RawClient::with_token("not an endpoint", "tok-1");

    assert!(
        matches!(&connected, Err(RawError::Endpoint(text)) if text == "not an endpoint"),
        "{:?}",
        connected.err()
    );
}

#[test]
fn a_token_that_no_header_can_carry_is_refused() {
    let connected = RawClient::with_token("http://127.0.0.1:1", "line\nbreak");

    assert!(
        matches!(connected, Err(RawError::TokenNotMetadata)),
        "{:?}",
        connected.err()
    );
}

#[test]
fn a_status_with_a_cause_reports_the_cause_as_its_source() {
    let mut status = Status::new(Code::Unavailable, "transport error");
    status.set_source(Arc::new(std::io::Error::from_raw_os_error(24)));

    let error = RawError::Status(status);

    let source = std::error::Error::source(&error).expect("the status has a cause");
    assert_eq!(
        source
            .source()
            .and_then(|cause| cause.downcast_ref::<std::io::Error>())
            .and_then(std::io::Error::raw_os_error),
        Some(24)
    );
}

#[test]
fn a_status_without_a_cause_has_no_source_to_report() {
    let error = RawError::Status(Status::new(Code::Unavailable, "transport error"));

    assert!(std::error::Error::source(&error).is_some_and(|status| status.source().is_none()));
}
