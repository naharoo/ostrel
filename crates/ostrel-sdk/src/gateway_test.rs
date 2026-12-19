use std::path::PathBuf;

use ostrel_proto::ostrel::gateway::v1::{
    CallHeader, CallStatus, CancelRequest, GetCallRequest, cancel_request,
};
use tonic::Code;

use tokio::time::Instant;

use super::*;
use crate::backoff::ReconnectBackoff;
use crate::bounds::Bounds;
use crate::config::{ClientId, ClientSecret, Credentials};
use crate::gateway::Following;
use crate::outcome::{Interruption, ProtocolViolation, StreamBroken};
use crate::responder::test_support::FakeNode;
use crate::rpc_code::RpcCode;
use crate::snapshot::CallState;
use crate::test_support::{Answer, FakeGateway, NOW, at, no_assertion, responded};
use crate::token::{ClientTokens, EndpointAnswer, TokenError, TokenSource};

/// A token source that issues a token named after how many it has issued.
fn issuing_tokens(issued: &Arc<Mutex<u32>>) -> TokenSource {
    let issued = Arc::clone(issued);
    TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(move |_form| {
            let issued = Arc::clone(&issued);
            Box::pin(async move {
                let mut count = issued.lock().expect("the test's own count");
                *count += 1;
                Ok(EndpointAnswer {
                    status: 200,
                    body: format!(r#"{{"access_token": "at-{count}", "expires_in": 900}}"#)
                        .into_bytes(),
                })
            })
        }),
    }
}

fn no_tokens() -> TokenSource {
    TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(|_form| {
            Box::pin(async { Err(TokenError::UnexpectedStatus { status: 503 }) })
        }),
    }
}

/// A federated client whose assertion no platform projected.
fn federated() -> Credentials {
    Credentials::Federation {
        assertion_file: PathBuf::from("/var/run/secrets/ostrel/token"),
        client_id: None,
    }
}

fn credentials() -> Credentials {
    Credentials::ClientSecret {
        client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    }
}

fn gateway(rpcs: GatewayRpcs, source: TokenSource) -> Gateway {
    of_client(rpcs, source, credentials())
}

fn of_client(rpcs: GatewayRpcs, source: TokenSource, credentials: Credentials) -> Gateway {
    Gateway::new(
        rpcs,
        ClientTokens::new(credentials, source, &Time::runtime()),
        ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO)),
        Time::runtime().with_wall(|| at(NOW)),
    )
}

fn cancelling() -> CancelRequest {
    CancelRequest {
        selector: Some(cancel_request::Selector::CallId(
            "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".to_owned(),
        )),
        reason: "the user aborted".to_owned(),
        on_behalf_of: String::new(),
    }
}

#[tokio::test(start_paused = true)]
async fn every_rpc_carries_the_client_s_access_token() -> Result<(), RpcFailed> {
    let issued = Arc::new(Mutex::new(0));
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![responded(b"the response")])])
        .reporting(vec![Ok(CallStatus {
            call_id: "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".to_owned(),
            op: "acme.orders.v1.Orders/Create".to_owned(),
            state: CallState::Completed.into(),
            ..CallStatus::default()
        })]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&issued));

    gateway
        .invoke(CallHeader::default(), Following::Result)
        .await?;
    gateway.cancel(cancelling()).await?;

    assert_eq!(fake.tokens(), vec!["at-1".to_owned(), "at-1".to_owned()]);
    Ok(())
}

/// A token source whose first token comes at once and whose every later one takes `slow`.
fn renewing_slowly(slow: Duration) -> TokenSource {
    let issued = Arc::new(Mutex::new(0_u32));
    TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(move |_form| {
            let issued = Arc::clone(&issued);
            Box::pin(async move {
                let count = {
                    let mut count = issued.lock().expect("the test's own count");
                    *count += 1;
                    *count
                };
                if count > 1 {
                    tokio::time::sleep(slow).await;
                }
                Ok(EndpointAnswer {
                    status: 200,
                    body: format!(r#"{{"access_token": "at-{count}", "expires_in": 900}}"#)
                        .into_bytes(),
                })
            })
        }),
    }
}

#[tokio::test(start_paused = true)]
async fn a_token_endpoint_that_is_slow_to_renew_a_refused_token_is_not_taken_for_a_node_that_does_not_answer()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(vec![
        Answer::Refused(Code::Unauthenticated, "the token expired"),
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway(fake.rpcs(), renewing_slowly(Duration::from_secs(30)));

    gateway
        .invoke(CallHeader::default(), Following::Result)
        .await?;

    assert_eq!(
        fake.abandonments(),
        0,
        "the renewal took longer than the attempt bound, which counts what the node takes and not the token endpoint"
    );
    assert_eq!(fake.tokens(), vec!["at-1".to_owned(), "at-2".to_owned()]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_read_refused_unauthenticated_is_asked_again_with_a_token_that_was_slow_to_renew_and_no_connection_is_given_up()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(Vec::new()).reporting(vec![
        Err((Code::Unauthenticated, "the token expired")),
        Ok(CallStatus {
            call_id: "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".to_owned(),
            op: "acme.orders.v1.Orders/Create".to_owned(),
            state: CallState::Completed.into(),
            ..CallStatus::default()
        }),
    ]);
    let gateway = gateway(fake.rpcs(), renewing_slowly(Duration::from_secs(30)));

    gateway.call_status(GetCallRequest::default()).await?;

    assert_eq!(fake.abandonments(), 0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_rpc_the_gateway_answers_unauthenticated_runs_once_more_with_a_renewed_token()
-> Result<(), RpcFailed> {
    let issued = Arc::new(Mutex::new(0));
    let fake = FakeGateway::answering(vec![
        Answer::Refused(Code::Unauthenticated, "the token expired"),
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&issued));

    gateway
        .invoke(CallHeader::default(), Following::Result)
        .await?;

    assert_eq!(fake.tokens(), vec!["at-1".to_owned(), "at-2".to_owned()]);
    assert_eq!(*issued.lock().expect("the test's own count"), 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_submission_refused_unauthenticated_then_never_written_then_unauthenticated_again_ends_unauthenticated_after_three_sendings()
 {
    let issued = Arc::new(Mutex::new(0));
    let fake = FakeGateway::answering(vec![
        Answer::Refused(Code::Unauthenticated, "the token expired"),
        Answer::NeverWritten,
        Answer::Refused(Code::Unauthenticated, "the renewed token too"),
        Answer::Closing(vec![responded(b"never asked")]),
    ]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&issued));

    let refused = gateway
        .invoke(CallHeader::default(), Following::Result)
        .await
        .expect_err("the token is renewed once in a submission");

    assert_eq!(
        refused,
        RpcFailed::Refused {
            code: RpcCode::Unauthenticated,
            message: "the renewed token too".to_owned()
        }
    );
    assert_eq!(
        fake.tokens(),
        vec!["at-1".to_owned(), "at-2".to_owned(), "at-2".to_owned()]
    );
    assert_eq!(
        fake.links(),
        vec![Link::Shared, Link::Shared, Link::Fresh],
        "the sending after the renewal is on the connection of the refused one, the third on a connection of its own"
    );
    assert_eq!(*issued.lock().expect("the test's own count"), 2);
}

#[tokio::test(start_paused = true)]
async fn a_submission_never_written_then_refused_unauthenticated_on_its_fresh_connection_is_sent_a_third_time_with_a_renewed_token()
-> Result<(), RpcFailed> {
    let issued = Arc::new(Mutex::new(0));
    let fake = FakeGateway::answering(vec![
        Answer::NeverWritten,
        Answer::Refused(Code::Unauthenticated, "the token expired"),
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&issued));

    gateway
        .invoke(CallHeader::default(), Following::Result)
        .await?;

    assert_eq!(
        fake.tokens(),
        vec!["at-1".to_owned(), "at-1".to_owned(), "at-2".to_owned()]
    );
    assert_eq!(fake.links(), vec![Link::Shared, Link::Fresh, Link::Fresh]);
    assert_eq!(*issued.lock().expect("the test's own count"), 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_second_unauthenticated_answer_reaches_the_caller_rather_than_looping() {
    let issued = Arc::new(Mutex::new(0));
    let fake = FakeGateway::answering(vec![
        Answer::Refused(Code::Unauthenticated, "the client is disabled"),
        Answer::Refused(Code::Unauthenticated, "the client is disabled"),
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&issued));

    let refused = gateway
        .invoke(CallHeader::default(), Following::Result)
        .await
        .expect_err("the gateway refuses the renewed token too");

    assert_eq!(
        refused,
        RpcFailed::Refused {
            code: RpcCode::Unauthenticated,
            message: "the client is disabled".to_owned()
        }
    );
    assert_eq!(fake.tokens().len(), 2, "the rpc is started exactly twice");
    assert_eq!(*issued.lock().expect("the test's own count"), 2);
}

#[tokio::test(start_paused = true)]
async fn an_rpc_of_a_caller_that_has_no_token_never_reaches_the_gateway() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![responded(b"the response")])]);
    let gateway = gateway(fake.rpcs(), no_tokens());

    let refused = gateway
        .invoke(CallHeader::default(), Following::Result)
        .await
        .expect_err("the token endpoint issues nothing");

    assert_eq!(
        refused,
        RpcFailed::NoToken(TokenError::UnexpectedStatus { status: 503 })
    );
    assert_eq!(fake.headers().len(), 0, "nothing is sent without a token");
}

#[tokio::test(start_paused = true)]
async fn an_rpc_the_gateway_refuses_reports_the_status_it_answered() {
    let fake = FakeGateway::answering(vec![Answer::Refused(
        Code::Unavailable,
        "the node is draining",
    )]);
    let issued = Arc::new(Mutex::new(0));
    let gateway = gateway(fake.rpcs(), issuing_tokens(&issued));

    let refused = gateway
        .invoke(CallHeader::default(), Following::Result)
        .await
        .expect_err("the node is draining");

    assert_eq!(
        refused,
        RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "the node is draining".to_owned()
        }
    );
    assert_eq!(
        refused.to_string(),
        "the gateway answered Unavailable: the node is draining"
    );
}

#[tokio::test(start_paused = true)]
async fn a_rpc_that_cannot_get_a_token_names_the_reason() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(fake.rpcs(), no_tokens());

    let refused = gateway
        .cancel(cancelling())
        .await
        .expect_err("the token endpoint issues nothing");

    assert_eq!(
        refused.to_string(),
        "the caller has no access token: the token endpoint answered 503, which is no token \
         response"
    );
}

#[tokio::test(start_paused = true)]
async fn a_gateway_reads_the_time_from_the_clock_it_was_built_with() {
    let fake = FakeGateway::answering(Vec::new());
    let issued = Arc::new(Mutex::new(0));

    assert_eq!(gateway(fake.rpcs(), issuing_tokens(&issued)).now(), at(NOW));
}

#[test]
fn every_way_an_rpc_can_fail_before_a_call_was_accepted_says_what_the_caller_may_conclude() {
    assert_eq!(
        RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "the node is draining".to_owned()
        }
        .before_accepted(),
        Interruption::BeforeAccepted {
            cause: StreamBroken::Rpc {
                code: RpcCode::Unavailable,
                message: "the node is draining".to_owned()
            }
        }
    );
    assert_eq!(
        RpcFailed::NoToken(TokenError::UnexpectedStatus { status: 503 }).before_accepted(),
        Interruption::Unauthenticated {
            cause: TokenError::UnexpectedStatus { status: 503 }
        }
    );
    assert_eq!(
        RpcFailed::Violated(ProtocolViolation::EmptyFrame).before_accepted(),
        Interruption::Protocol(ProtocolViolation::EmptyFrame)
    );
}

#[test]
fn a_status_that_carries_a_transport_error_is_no_answer_of_the_gateway() {
    let transport = Status::from_error("operation was canceled".into());
    let mut transport_cancelled = Status::cancelled("operation was canceled");
    transport_cancelled.set_source(Arc::from(Box::<dyn std::error::Error + Send + Sync>::from(
        "a reset",
    )));
    let written = Status::cancelled("the gateway wrote this");

    assert_eq!(
        refused(&transport_cancelled),
        RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "operation was canceled".to_owned()
        }
    );
    assert_eq!(
        refused(&written),
        RpcFailed::Refused {
            code: RpcCode::Cancelled,
            message: "the gateway wrote this".to_owned()
        }
    );
    assert!(carries_transport_error(&transport));
    assert!(!carries_transport_error(&written));
}

#[test]
fn every_way_an_rpc_can_fail_to_attach_says_what_the_caller_may_conclude() {
    assert_eq!(
        RpcFailed::NoToken(TokenError::UnexpectedStatus { status: 503 }).on_attach(),
        Interruption::AttachUnauthenticated {
            cause: TokenError::UnexpectedStatus { status: 503 }
        }
    );
    assert_eq!(
        RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "the node is draining".to_owned()
        }
        .on_attach(),
        Interruption::BeforeAccepted {
            cause: StreamBroken::Rpc {
                code: RpcCode::Unavailable,
                message: "the node is draining".to_owned()
            }
        }
    );
    assert_eq!(
        RpcFailed::Violated(ProtocolViolation::EmptyFrame).on_attach(),
        Interruption::Protocol(ProtocolViolation::EmptyFrame)
    );
}

#[tokio::test(start_paused = true)]
async fn an_rpc_of_a_federated_client_whose_assertion_is_not_projected_sends_nothing() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![responded(b"never")])]);
    let issued = Arc::new(Mutex::new(0));
    let gateway = of_client(fake.rpcs(), issuing_tokens(&issued), federated());

    let refused = gateway
        .invoke(CallHeader::default(), Following::Result)
        .await
        .expect_err("nothing is projected");

    assert_eq!(
        refused.to_string(),
        "the caller has no access token: cannot read the client assertion from \
         `/var/run/secrets/ostrel/token`: entity not found"
    );
    assert_eq!(fake.headers().len(), 0);
}

/// The `Hello` a responder opens its session with.
fn opening() -> SessionClientFrame {
    crate::responder::frames::hello(None)
}

fn session_gateway(node: &Arc<FakeNode>, source: TokenSource) -> Gateway {
    gateway(node.rpcs(), source)
}

#[tokio::test(start_paused = true)]
async fn a_session_is_opened_with_the_client_s_access_token_and_carries_frames_both_ways() {
    let issued = Arc::new(Mutex::new(0));
    let node = FakeNode::new();
    let gateway = session_gateway(&node, issuing_tokens(&issued));

    let stream = gateway
        .session(opening())
        .await
        .expect("the node accepts the session");
    let mut session = node.session().await;

    assert_eq!(node.tokens(), ["at-1"]);
    session.hello().await;
    stream
        .outgoing
        .try_send(crate::responder::frames::drain())
        .expect("the session has room for a frame");
    session.drain().await;
}

#[tokio::test(start_paused = true)]
async fn a_session_the_gateway_answers_unauthenticated_is_opened_once_more_with_a_renewed_token() {
    let issued = Arc::new(Mutex::new(0));
    let node = FakeNode::new();
    node.refuses(Status::unauthenticated("the token expired"));
    let gateway = session_gateway(&node, issuing_tokens(&issued));

    gateway
        .session(opening())
        .await
        .expect("the renewed token is accepted");

    assert_eq!(node.tokens(), ["at-1", "at-2"]);
}

#[tokio::test(start_paused = true)]
async fn a_second_unauthenticated_answer_to_a_session_reaches_the_responder_rather_than_looping() {
    let issued = Arc::new(Mutex::new(0));
    let node = FakeNode::new();
    node.refuses(Status::unauthenticated("the client is disabled"));
    node.refuses(Status::unauthenticated("the client is disabled"));
    let gateway = session_gateway(&node, issuing_tokens(&issued));

    let Err(refused) = gateway.session(opening()).await else {
        panic!("the gateway refuses the renewed token too");
    };

    assert_eq!(
        refused,
        RpcFailed::Refused {
            code: RpcCode::Unauthenticated,
            message: "the client is disabled".to_owned()
        }
    );
    assert_eq!(node.tokens().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_current_token_is_the_held_one_until_it_is_renewed() {
    let issued = Arc::new(Mutex::new(0));
    let gateway = gateway(
        FakeGateway::answering(Vec::new()).rpcs(),
        issuing_tokens(&issued),
    );

    let first = gateway.current_token().await.expect("a token");
    let same = gateway.current_token().await.expect("a token");
    gateway.renew_token();
    let renewed = gateway.current_token().await.expect("a token");

    assert_eq!(first.expose(), "at-1");
    assert_eq!(same.expose(), "at-1");
    assert_eq!(renewed.expose(), "at-2");
}

#[tokio::test(start_paused = true)]
async fn the_current_token_of_a_client_that_has_none_says_why() {
    let gateway = gateway(FakeGateway::answering(Vec::new()).rpcs(), no_tokens());

    let error = gateway
        .current_token()
        .await
        .expect_err("no token endpoint answers");

    assert_eq!(error, TokenError::UnexpectedStatus { status: 503 });
}

/// A gateway whose wall clock is the paused clock of the test, so a delayed answer moves it exactly.
fn gateway_on_the_test_clock(rpcs: GatewayRpcs) -> Gateway {
    let started = Instant::now();
    Gateway::new(
        rpcs,
        ClientTokens::new(
            credentials(),
            issuing_tokens(&Arc::new(Mutex::new(0))),
            &Time::runtime(),
        ),
        ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO)),
        Time::runtime().with_wall(move || at(NOW) + started.elapsed()),
    )
    .with_bounds(Bounds::default().attempt(Duration::from_secs(3600)))
}

fn header_with_timeout(seconds: i64) -> CallHeader {
    CallHeader {
        op: "acme.orders.v1.Orders/Create".to_owned(),
        timeout: Some(prost_types::Duration { seconds, nanos: 0 }),
        ..CallHeader::default()
    }
}

fn never_written_failure() -> RpcFailed {
    RpcFailed::Refused {
        code: RpcCode::Unavailable,
        message: "the connection could not be made".to_owned(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_the_connection_never_wrote_is_submitted_once_more_with_the_same_header()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(vec![
        Answer::NeverWritten,
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&Arc::new(Mutex::new(0))));
    let header = CallHeader {
        client_request_id: "0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".to_owned(),
        idempotency_key: "order-17".to_owned(),
        ..CallHeader::default()
    };

    gateway.invoke(header.clone(), Following::Result).await?;

    assert_eq!(fake.headers(), vec![header.clone(), header]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_request_never_written_twice_is_submitted_twice_and_fails_with_the_second_failure() {
    let fake = FakeGateway::answering(vec![
        Answer::NeverWrittenSaying("the shared connection could not be made"),
        Answer::NeverWrittenSaying("the fresh connection could not be made"),
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&Arc::new(Mutex::new(0))));

    let failed = gateway
        .invoke(CallHeader::default(), Following::Result)
        .await
        .err();

    assert_eq!(
        failed,
        Some(RpcFailed::Unwritten {
            message: "the fresh connection could not be made".to_owned()
        })
    );
    assert_eq!(
        fake.headers().len(),
        2,
        "a request is submitted again once, never twice"
    );
}

#[tokio::test(start_paused = true)]
async fn a_request_never_written_and_then_cut_on_its_fresh_connection_may_have_been_written() {
    let fake = FakeGateway::answering(vec![
        Answer::NeverWrittenSaying("the shared connection could not be made"),
        Answer::Refused(Code::Unavailable, "the node answered this status"),
    ]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&Arc::new(Mutex::new(0))));

    let failed = gateway
        .invoke(CallHeader::default(), Following::Result)
        .await
        .err();

    assert_eq!(
        failed,
        Some(RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "the node answered this status".to_owned()
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_failure_that_does_not_prove_the_request_unwritten_is_not_submitted_again() {
    let fake = FakeGateway::answering(vec![
        Answer::Refused(Code::Unavailable, "the node answered this status"),
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&Arc::new(Mutex::new(0))));

    let failed = gateway
        .invoke(CallHeader::default(), Following::Result)
        .await
        .err();

    assert_eq!(
        failed,
        Some(RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "the node answered this status".to_owned()
        })
    );
    assert_eq!(fake.headers().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_request_never_written_is_not_submitted_again_once_the_call_s_deadline_has_passed() {
    let fake = FakeGateway::answering(vec![
        Answer::Delayed(Duration::from_secs(30), Box::new(Answer::NeverWritten)),
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway_on_the_test_clock(fake.rpcs());

    let failed = gateway
        .invoke(header_with_timeout(30), Following::Result)
        .await
        .err();

    assert_eq!(failed, Some(never_written_failure()));
    assert_eq!(
        fake.headers().len(),
        1,
        "the whole timeout was used up by the first attempt"
    );
}

#[tokio::test(start_paused = true)]
async fn a_request_never_written_is_submitted_again_with_the_time_the_call_has_left()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(vec![
        Answer::Delayed(Duration::from_secs(10), Box::new(Answer::NeverWritten)),
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway_on_the_test_clock(fake.rpcs());

    gateway
        .invoke(header_with_timeout(30), Following::Result)
        .await?;

    assert_eq!(
        fake.headers()
            .iter()
            .map(|header| header.timeout)
            .collect::<Vec<_>>(),
        vec![
            Some(prost_types::Duration {
                seconds: 30,
                nanos: 0
            }),
            Some(prost_types::Duration {
                seconds: 20,
                nanos: 0
            })
        ]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_time_left_for_the_second_sending_is_counted_on_the_monotonic_clock()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(vec![
        Answer::Delayed(Duration::from_secs(10), Box::new(Answer::NeverWritten)),
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let started = Instant::now();
    let an_hour = Duration::from_secs(3600);
    let gateway = Gateway::new(
        fake.rpcs(),
        ClientTokens::new(
            credentials(),
            issuing_tokens(&Arc::new(Mutex::new(0))),
            &Time::runtime(),
        ),
        ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO)),
        Time::runtime().with_wall(move || {
            let elapsed = started.elapsed();
            if elapsed < Duration::from_secs(10) {
                at(NOW) + elapsed
            } else {
                at(NOW) + elapsed - an_hour
            }
        }),
    )
    .with_bounds(Bounds::default().attempt(an_hour));

    gateway
        .invoke(header_with_timeout(30), Following::Result)
        .await?;

    assert_eq!(
        fake.headers()
            .iter()
            .map(|header| header.timeout)
            .collect::<Vec<_>>(),
        vec![
            Some(prost_types::Duration {
                seconds: 30,
                nanos: 0
            }),
            Some(prost_types::Duration {
                seconds: 20,
                nanos: 0
            })
        ],
        "the wall clock stepped back an hour during the first sending, and the time left is still what the caller's timeout leaves"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_first_submission_is_written_on_the_shared_connection_and_one_made_again_on_a_fresh_one()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(vec![
        Answer::NeverWritten,
        Answer::Closing(vec![responded(b"the response")]),
    ]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&Arc::new(Mutex::new(0))));

    gateway
        .invoke(CallHeader::default(), Following::Result)
        .await?;

    assert_eq!(fake.links(), vec![Link::Shared, Link::Fresh]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_request_the_gateway_answered_is_written_on_the_shared_connection_only()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![responded(b"the response")])]);
    let gateway = gateway(fake.rpcs(), issuing_tokens(&Arc::new(Mutex::new(0))));

    gateway
        .invoke(CallHeader::default(), Following::Result)
        .await?;

    assert_eq!(fake.links(), vec![Link::Shared]);
    Ok(())
}

/// How long `future` takes on the paused clock of the test.
async fn timed<T>(future: impl Future<Output = T>) -> (T, Duration) {
    let started = Instant::now();
    let answered = future.await;
    (answered, started.elapsed())
}

fn bounded_gateway(fake: &Arc<FakeGateway>, bounds: Bounds) -> Gateway {
    gateway(fake.rpcs(), issuing_tokens(&Arc::new(Mutex::new(0)))).with_bounds(bounds)
}

fn unavailable_without_an_answer(answered: &Result<impl std::fmt::Debug, RpcFailed>) -> bool {
    matches!(answered, Err(RpcFailed::NoNodeAnswered))
}

#[tokio::test(start_paused = true)]
async fn an_invoke_a_node_accepts_and_never_answers_ends_unavailable_at_the_attempt_bound_and_gives_its_connection_up()
 {
    let fake = FakeGateway::answering(vec![Answer::NeverAnswers]);
    let gateway = bounded_gateway(&fake, Bounds::default());

    let (answered, took) = timed(gateway.invoke(CallHeader::default(), Following::Result)).await;

    assert!(unavailable_without_an_answer(&answered));
    assert_eq!(
        took,
        Duration::from_secs(10),
        "a call with no timeout ends at the bound"
    );
    assert_eq!(
        fake.abandonments(),
        1,
        "the next submission is on a connection of its own"
    );
}

#[tokio::test(start_paused = true)]
async fn the_bound_of_an_invoke_is_the_attempt_setting_or_what_the_calls_timeout_leaves_if_shorter()
{
    for (attempt, timeout, bound) in [
        (3, None, 3),
        (10, Some(4), 4),
        (10, Some(20), 10),
        (3, Some(3), 3),
    ] {
        let fake = FakeGateway::answering(vec![Answer::NeverAnswers]);
        let gateway = bounded_gateway(
            &fake,
            Bounds::default().attempt(Duration::from_secs(attempt)),
        );
        let header = timeout.map_or_else(CallHeader::default, header_with_timeout);

        let (answered, took) = timed(gateway.invoke(header, Following::Result)).await;

        assert!(
            unavailable_without_an_answer(&answered),
            "{attempt} {timeout:?}"
        );
        assert_eq!(
            took,
            Duration::from_secs(bound),
            "attempt {attempt} s, timeout {timeout:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn an_invoke_answered_a_moment_before_the_bound_is_answered_and_gives_nothing_up()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(vec![Answer::Delayed(
        Duration::from_secs(10) - Duration::from_nanos(1),
        Box::new(Answer::Closing(vec![responded(b"the response")])),
    )]);
    let gateway = bounded_gateway(&fake, Bounds::default());

    gateway
        .invoke(CallHeader::default(), Following::Result)
        .await?;

    assert_eq!(fake.abandonments(), 0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_cancel_a_node_never_answers_is_asked_again_on_a_fresh_connection_after_the_bound()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(Vec::new())
        .reporting(vec![Ok(CallStatus {
            call_id: "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".to_owned(),
            op: "acme.orders.v1.Orders/Create".to_owned(),
            state: CallState::Running.into(),
            ..CallStatus::default()
        })])
        .silent_to_the_next_reads(1);
    let gateway = bounded_gateway(&fake, Bounds::default());

    let (answered, took) = timed(gateway.cancel(cancelling())).await;

    answered?;
    assert_eq!(took, Duration::from_secs(10));
    assert_eq!(fake.cancels().len(), 2, "asked again");
    assert_eq!(fake.abandonments(), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_status_read_a_node_never_answers_is_asked_again_on_a_fresh_connection_after_the_bound()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(Vec::new())
        .reporting(vec![Ok(CallStatus {
            call_id: "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".to_owned(),
            op: "acme.orders.v1.Orders/Create".to_owned(),
            state: CallState::Running.into(),
            ..CallStatus::default()
        })])
        .silent_to_the_next_reads(1);
    let gateway = bounded_gateway(&fake, Bounds::default().attempt(Duration::from_secs(2)));

    let (answered, took) = timed(gateway.call_status(GetCallRequest {
        call_id: "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".to_owned(),
        include_result: false,
        on_behalf_of: String::new(),
    }))
    .await;

    answered?;
    assert_eq!(took, Duration::from_secs(2));
    assert_eq!(fake.reads.lock().expect("the test's own reads").len(), 2);
    assert_eq!(fake.abandonments(), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_read_a_node_never_answers_is_asked_three_times_and_then_ends_unavailable() {
    let fake = FakeGateway::answering(Vec::new()).silent_to_the_next_reads(9);
    let gateway = bounded_gateway(&fake, Bounds::default());

    let (answered, took) = timed(gateway.cancel(cancelling())).await;

    assert!(unavailable_without_an_answer(&answered));
    assert_eq!(took, Duration::from_secs(30));
    assert_eq!(fake.cancels().len(), 3);
    assert_eq!(fake.abandonments(), 3);
}
