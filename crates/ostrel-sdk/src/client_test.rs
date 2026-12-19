use std::path::PathBuf;
use std::time::Duration;

use opentelemetry::trace::TraceContextExt as _;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallStatus, Credits, KeySelector, cancel_request, invoke_server_frame::Frame,
};
use tokio::time::{Instant, sleep, timeout};
use tonic::Code;

use super::*;
use crate::backoff::ReconnectBackoff;
use crate::bounds::Bounds;
use crate::codes::{Executed, OutcomeCode};
use crate::config::{ClientId, ClientSecret, Credentials};
use crate::conversation::{KEEPALIVE_INTERVAL, MISSED_KEEPALIVES, ProgressReport};
use crate::gateway::Following;
use crate::gateway::Gateway;
use crate::handle::BranchResult;
use crate::outcome::{Completion, Interruption, ProtocolViolation, ServerFrameKind, StreamBroken};
use crate::rpc_code::RpcCode;
use crate::snapshot::CallState;
use crate::test_support::{
    Answer, FakeGateway, NOW, accepted, accepted_attaching, at, branch, branch_result, decided,
    failed, moved, no_assertion, progress, progress_of, responded, within_real_time,
};
use crate::token::{ClientTokens, EndpointAnswer, TokenError, TokenSource};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const OP: &str = "acme.orders.v1.Orders/Create";
const DEADLINE: u64 = NOW + 30;

fn call_id() -> CallId {
    CALL.parse().expect("the test's own call id")
}

fn create() -> Call {
    Call::of(
        OP.parse().expect("the test's own op id"),
        b"the request".to_vec(),
    )
}

fn source(answer: Result<EndpointAnswer, TokenError>) -> TokenSource {
    TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(move |_form| {
            let answer = answer.clone();
            Box::pin(async move { answer })
        }),
    }
}

fn issuing() -> TokenSource {
    source(Ok(EndpointAnswer {
        status: 200,
        body: br#"{"access_token": "at-1", "expires_in": 900}"#.to_vec(),
    }))
}

fn client(fake: &Arc<FakeGateway>, tokens: TokenSource) -> Client {
    let credentials = Credentials::ClientSecret {
        client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    };
    Client::over(Arc::new(Gateway::new(
        fake.rpcs(),
        ClientTokens::new(credentials, tokens, &Time::runtime()),
        ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO)),
        Time::runtime().with_wall(|| at(NOW)),
    )))
}

#[tokio::test(start_paused = true)]
async fn a_call_ostrel_accepts_answers_with_a_handle_on_it() -> Result<(), Failure> {
    let fake = FakeGateway::answering(vec![Answer::Silent(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])]);
    let client = client(&fake, issuing());

    let attachment = client.start(create()).await?;

    let Attachment::Running(handle) = attachment else {
        panic!("an accepted call is running, got {attachment:?}");
    };
    assert_eq!(handle.call_id(), call_id());
    assert_eq!(handle.deadline(), at(DEADLINE));
    let headers = fake.headers();
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].op, OP);
    assert_eq!(headers[0].payload, Some(b"the request".to_vec()));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_call_ostrel_refuses_answers_with_how_it_ended_and_no_handle() -> Result<(), Failure> {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![failed(
        OutcomeCode::Rejected,
        Executed::No,
    )])]);
    let client = client(&fake, issuing());

    let attachment = client.start(create()).await?;

    let Attachment::Ended(Completion::Failed(failure)) = attachment else {
        panic!("a refused call ended, got {attachment:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Rejected);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_call_whose_stream_breaks_before_ostrel_accepted_it_is_never_sent_again() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"twice!"),
        ]),
    ]);
    let client = client(&fake, issuing());

    let failure = client
        .start(create())
        .await
        .expect_err("the call may have been admitted, so nothing may be concluded");

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(
        failure.executed(),
        Executed::Unknown,
        "the node may have admitted the call already"
    );
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Closed
        })
    );
    assert_eq!(fake.headers().len(), 1, "the call was submitted once");
    assert_eq!(fake.attachments().len(), 0, "and never attached");
}

#[tokio::test(start_paused = true)]
async fn a_call_whose_rpc_the_gateway_refuses_is_never_sent_again() {
    let fake = FakeGateway::answering(vec![
        Answer::Refused(Code::Unavailable, "the node is draining"),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"twice!"),
        ]),
    ]);
    let client = client(&fake, issuing());

    let failure = client
        .start(create())
        .await
        .expect_err("a refused invoke may still have reached the node");

    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Rpc {
                code: RpcCode::Unavailable,
                message: "the node is draining".to_owned()
            }
        })
    );
    assert_eq!(fake.headers().len(), 1, "the call was submitted once");
}

#[tokio::test(start_paused = true)]
async fn a_call_whose_stream_goes_silent_before_ostrel_accepted_it_is_never_sent_again() {
    let fake = FakeGateway::answering(vec![
        Answer::Silent(Vec::new()),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"twice!"),
        ]),
    ]);
    let client = client(&fake, issuing());

    let failure = within_real_time(
        "a silent stream is called broken instead of being waited on for ever",
        client.start(create()),
    )
    .await
    .expect_err("a stream that says nothing decides nothing");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Silent {
                without_a_frame: KEEPALIVE_INTERVAL * MISSED_KEEPALIVES
            }
        })
    );
    assert_eq!(fake.headers().len(), 1, "the call was submitted once");
}

#[tokio::test(start_paused = true)]
async fn a_call_of_a_caller_that_has_no_token_is_never_sent_at_all() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![responded(b"never")])]);
    let client = client(
        &fake,
        source(Err(TokenError::UnexpectedStatus { status: 503 })),
    );

    let failure = client
        .start(create())
        .await
        .expect_err("the token endpoint issues nothing");

    assert_eq!(failure.code(), OutcomeCode::Rejected);
    assert_eq!(
        failure.executed(),
        Executed::No,
        "a call with no token never left the process"
    );
    assert_eq!(fake.headers().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn an_attach_of_a_caller_that_has_no_token_leaves_what_ran_unknown() {
    let fake = FakeGateway::answering(Vec::new());
    let client = client(
        &fake,
        source(Err(TokenError::UnexpectedStatus { status: 503 })),
    );

    let failure = client
        .attach(call_id(), None)
        .await
        .expect_err("the token endpoint issues nothing");

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(
        failure.executed(),
        Executed::Unknown,
        "the call is one Ostrel accepted, which may have run"
    );
    assert_eq!(fake.attachments().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_call_that_waits_for_how_it_ends_answers_the_response() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        responded(b"the response"),
    ])]);
    let client = client(&fake, issuing());

    assert_eq!(
        client.call(create()).await,
        Completion::Response(b"the response".to_vec())
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_that_waits_for_how_it_ends_answers_a_refusal_too() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![failed(
        OutcomeCode::NoResponders,
        Executed::No,
    )])]);
    let client = client(&fake, issuing());

    let completion = client.call(create()).await;

    let Completion::Failed(failure) = completion else {
        panic!("a call with no responders failed, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::NoResponders);
}

#[tokio::test(start_paused = true)]
async fn a_gateway_that_completes_a_call_it_never_accepted_breaks_the_protocol() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![responded(b"the response")])]);
    let client = client(&fake, issuing());

    let failure = client
        .start(create())
        .await
        .expect_err("a response before an accepted call is no call to hold");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::CompletedBeforeAccepted
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_gateway_that_reports_progress_before_it_accepted_a_call_breaks_the_protocol() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        progress(),
        accepted(call_id(), at(DEADLINE)),
    ])]);
    let client = client(&fake, issuing());

    let failure = client
        .start(create())
        .await
        .expect_err("progress on a call that was not accepted is no call");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(ProtocolViolation::BeforeAccepted {
            frame: ServerFrameKind::Progress
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn attaching_to_a_running_call_answers_with_a_handle_on_it() -> Result<(), Failure> {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Silent(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])]);
    let client = client(&fake, issuing());

    let attachment = client.attach(call_id(), None).await?;

    let Attachment::Running(handle) = attachment else {
        panic!("a running call is attached to, got {attachment:?}");
    };
    assert_eq!(handle.call_id(), call_id());
    let attachments = fake.attachments();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].call_id, CALL);
    assert_eq!(
        attachments[0].timeout, None,
        "no timeout asks for the call's own"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_with_a_timeout_of_its_own_names_it() -> Result<(), Failure> {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Silent(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])]);
    let client = client(&fake, issuing());

    client
        .attach(
            call_id(),
            Some(CallTimeout::try_from(Duration::from_secs(5)).expect("a timeout")),
        )
        .await?;

    assert_eq!(
        fake.attachments()[0].timeout,
        Some(prost_types::Duration {
            seconds: 5,
            nanos: 0
        })
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_to_a_call_that_already_ended_answers_how_it_ended() -> Result<(), Failure> {
    let fake = FakeGateway::answering(Vec::new())
        .attaching(vec![Answer::Closing(vec![responded(b"the response")])]);
    let client = client(&fake, issuing());

    let attachment = client.attach(call_id(), None).await?;

    let Attachment::Ended(completion) = attachment else {
        panic!("a finished call is answered its result, got {attachment:?}");
    };
    assert_eq!(completion, Completion::Response(b"the response".to_vec()));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_to_a_finished_broadcast_answers_how_it_ended_from_the_final_frame_alone()
-> Result<(), Failure> {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![decided(
        b"one",
        vec![branch_result("east", b"one")],
    )])]);
    let client = client(&fake, issuing());

    let attachment = client.attach(call_id(), None).await?;

    let Attachment::Ended(completion) = attachment else {
        panic!("a finished Broadcast is answered its outcome, got {attachment:?}");
    };
    assert_eq!(completion, Completion::Response(b"one".to_vec()));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_to_a_finished_broadcast_that_ended_without_a_response_answers_the_failure()
-> Result<(), Failure> {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![failed(
        OutcomeCode::NoResponders,
        Executed::No,
    )])]);
    let client = client(&fake, issuing());

    let attachment = client.attach(call_id(), None).await?;

    let Attachment::Ended(Completion::Failed(failure)) = attachment else {
        panic!("a finished call is answered its failure, got {attachment:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::NoResponders);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_to_a_call_no_node_knows_answers_the_refusal() -> Result<(), Failure> {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![failed(
        OutcomeCode::Rejected,
        Executed::Unknown,
    )])]);
    let client = client(&fake, issuing());

    let attachment = client.attach(call_id(), None).await?;

    let Attachment::Ended(Completion::Failed(failure)) = attachment else {
        panic!("a call no node knows is refused, got {attachment:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Rejected);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_expecting_an_op_names_it_in_the_header() -> Result<(), Failure> {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Silent(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])]);
    let client = client(&fake, issuing());

    client
        .attach_expecting(&OP.parse().expect("an op id"), call_id(), None)
        .await?;

    let attachments = fake.attachments();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].call_id, CALL);
    assert_eq!(attachments[0].expected_op, OP);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_expecting_no_op_names_none_in_the_header() -> Result<(), Failure> {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Silent(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])]);
    let client = client(&fake, issuing());

    client.attach(call_id(), None).await?;

    assert_eq!(fake.attachments()[0].expected_op, "");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_attach_the_node_refused_for_another_op_reaches_the_caller_as_that_failure()
-> Result<(), Failure> {
    use ostrel_gateway_proto::ostrel::gateway::v1::{Final, Outcome};
    let refusal = Frame::Final(Final {
        outcome: Some(Outcome {
            code: OutcomeCode::IdempotencyConflict.into(),
            executed: Executed::No.into(),
            detail: "the call is of acme.orders.v1.Orders/Create, not of the expected acme.orders.v1.Orders/Amend".to_owned(),
            detail_code: "ATTACH_OP_MISMATCH".to_owned(),
            call_id: CALL.to_owned(),
            ..Outcome::default()
        }),
        payload: Vec::new(),
        branches: Vec::new(),
    });
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![refusal])]);
    let client = client(&fake, issuing());

    let attachment = client
        .attach_expecting(
            &"acme.orders.v1.Orders/Amend".parse().expect("an op id"),
            call_id(),
            None,
        )
        .await?;

    let Attachment::Ended(Completion::Failed(failure)) = attachment else {
        panic!("a call of another op is refused, got {attachment:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::IdempotencyConflict);
    assert_eq!(failure.executed(), Executed::No);
    assert_eq!(failure.detail_code(), "ATTACH_OP_MISMATCH");
    assert_eq!(
        failure.detail(),
        "the call is of acme.orders.v1.Orders/Create, not of the expected acme.orders.v1.Orders/Amend"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_call_by_its_id_reaches_the_gateway() -> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(Vec::new()).reporting(vec![Ok(CallStatus {
        call_id: CALL.to_owned(),
        op: OP.to_owned(),
        state: CallState::Completed.into(),
        cancel_requested: true,
        ..CallStatus::default()
    })]);
    let client = client(&fake, issuing());

    let snapshot = client
        .cancel(
            call_id(),
            CancelReason::try_from("the user aborted".to_owned()).expect("a reason"),
        )
        .await?;

    assert!(snapshot.cancel_requested());
    assert_eq!(
        fake.cancels()[0].selector,
        Some(cancel_request::Selector::CallId(CALL.to_owned()))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_status_read_asks_for_the_result_only_when_the_caller_wants_it() -> Result<(), RpcFailed>
{
    let fake = FakeGateway::answering(Vec::new()).reporting(vec![
        Ok(CallStatus {
            call_id: CALL.to_owned(),
            op: OP.to_owned(),
            state: CallState::Running.into(),
            ..CallStatus::default()
        }),
        Ok(CallStatus {
            call_id: CALL.to_owned(),
            op: OP.to_owned(),
            state: CallState::Running.into(),
            ..CallStatus::default()
        }),
    ]);
    let client = client(&fake, issuing());

    client.call_status(call_id(), StatusRead::StateOnly).await?;
    client
        .call_status(call_id(), StatusRead::WithResult)
        .await?;

    let reads = fake.reads.lock().expect("the test's own reads").clone();
    assert_eq!(reads.len(), 2);
    assert_eq!(reads[0].call_id, CALL);
    assert!(!reads[0].include_result);
    assert!(reads[1].include_result);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_status_read_the_gateway_refuses_reports_the_status_it_answered() {
    let fake =
        FakeGateway::answering(Vec::new()).reporting(vec![Err((Code::NotFound, "unknown call"))]);
    let client = client(&fake, issuing());

    let refused = client
        .call_status(call_id(), StatusRead::StateOnly)
        .await
        .expect_err("no node knows the call");

    assert_eq!(
        refused,
        RpcFailed::Refused {
            code: RpcCode::NotFound,
            message: "unknown call".to_owned()
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_status_the_gateway_answers_that_breaks_the_protocol_is_reported() {
    let fake = FakeGateway::answering(Vec::new()).reporting(vec![Ok(CallStatus {
        call_id: CALL.to_owned(),
        op: "Orders/Create".to_owned(),
        state: CallState::Running.into(),
        ..CallStatus::default()
    })]);
    let client = client(&fake, issuing());

    let refused = client
        .call_status(call_id(), StatusRead::StateOnly)
        .await
        .expect_err("the op is no op id");

    assert_eq!(
        refused,
        RpcFailed::Violated(ProtocolViolation::StatusOpNotAnOpId {
            op: "Orders/Create".to_owned()
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_client_configured_with_no_endpoint_cannot_be_built() {
    let error = Client::from_env()
        .await
        .expect_err("this suite runs without Ostrel's environment variables");

    assert_eq!(
        error.to_string(),
        "`OSTREL_ENDPOINT` is required and names the gateway a caller reaches"
    );
}

#[tokio::test(start_paused = true)]
async fn a_client_of_a_gateway_whose_certificate_authority_cannot_be_read_cannot_be_built() {
    let config = Config {
        endpoint: "https://ostrel.ostrel.svc:7700"
            .parse()
            .expect("the test's own endpoint"),
        token_endpoint: "https://ostrel.ostrel.svc:7700/oauth2/token"
            .parse()
            .expect("the test's own endpoint"),
        credentials: Credentials::ClientSecret {
            client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
            secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
        },
        certificate_authority: Some(PathBuf::from("/no/such/authority.pem")),
        bounds: Bounds::default(),
    };

    let error = Client::connect(&config)
        .await
        .expect_err("the authority file does not exist");

    assert!(
        error
            .to_string()
            .starts_with("cannot read the certificate authority in `/no/such/authority.pem`"),
        "{error}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_frame_of_a_streaming_call_before_an_accepted_one_breaks_the_protocol() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![Frame::Credits(Credits {
        items: 4,
        bytes: 0,
    })])]);
    let client = client(&fake, issuing());

    let failure = client
        .start(create())
        .await
        .expect_err("credits are no frame of a request-response call");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::UnexpectedFrame {
                frame: ServerFrameKind::Credits
            }
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_a_draining_node_moves_before_accepting_it_is_never_sent_again() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(vec![moved("DRAINING")]),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"twice!"),
        ]),
    ]);
    let client = client(&fake, issuing());

    let failure = client
        .start(create())
        .await
        .expect_err("a moved call that was never accepted has no call id to attach by");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Moved {
                reason: "DRAINING".to_owned()
            }
        })
    );
    assert_eq!(fake.headers().len(), 1, "the call was submitted once");
}

#[tokio::test(start_paused = true)]
async fn a_client_names_itself_and_the_features_it_uses_on_every_rpc() {
    assert_eq!(SDK_NAME, "ostrel-rust");
    assert_eq!(SDK_VERSION, env!("CARGO_PKG_VERSION"));
    assert_eq!(CAPABILITIES, "attach,cancel_by_key,moved,progress");
    assert_eq!(
        BROADCAST_CAPABILITIES,
        "attach,broadcast,cancel_by_key,moved,progress"
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_that_waits_for_how_it_ends_answers_a_stream_that_broke_before_it_was_accepted() {
    let fake = FakeGateway::answering(vec![Answer::Closing(Vec::new())]);
    let client = client(&fake, issuing());

    let completion = client.call(create()).await;

    let Completion::Failed(failure) = completion else {
        panic!("a call whose stream broke failed, got {completion:?}");
    };
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(fake.headers().len(), 1, "the call was submitted once");
}

#[tokio::test(start_paused = true)]
async fn an_attach_the_gateway_refuses_reports_the_status_it_answered() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Refused(
        Code::PermissionDenied,
        "the caller may not attach",
    )]);
    let client = client(&fake, issuing());

    let failure = client
        .attach(call_id(), None)
        .await
        .expect_err("the caller may not attach");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Rpc {
                code: RpcCode::PermissionDenied,
                message: "the caller may not attach".to_owned()
            }
        })
    );
}

#[tokio::test(start_paused = true)]
async fn an_attach_the_gateway_answers_about_another_call_breaks_the_protocol() {
    let another: CallId = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70"
        .parse()
        .expect("the test's own call id");
    let fake = FakeGateway::answering(Vec::new())
        .attaching(vec![Answer::Silent(vec![accepted(another, at(DEADLINE))])]);
    let client = client(&fake, issuing());

    let failure = client
        .attach(call_id(), None)
        .await
        .expect_err("another call's result is never read");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::AttachedAnotherCall {
                call_id: another.to_string()
            }
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_client_prints_itself_without_its_connection_or_its_token() {
    let fake = FakeGateway::answering(Vec::new());

    assert_eq!(format!("{:?}", client(&fake, issuing())), "Client");
}

/// Reaches a real socket on a closed port, so no wall clock is waited on: the connection is refused at once.
#[tokio::test]
async fn a_client_whose_token_endpoint_cannot_be_reached_cannot_be_built() {
    let refusing = tokio::net::TcpSocket::new_v4().expect("the test's own socket");
    refusing
        .bind("127.0.0.1:0".parse().expect("an address"))
        .expect("the test's own port");
    let address = refusing.local_addr().expect("the test's own address");
    let config = Config {
        endpoint: format!("http://{address}").parse().expect("an endpoint"),
        token_endpoint: format!("http://{address}/oauth2/token")
            .parse()
            .expect("an endpoint"),
        credentials: Credentials::ClientSecret {
            client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
            secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
        },
        certificate_authority: None,
        bounds: Bounds::default(),
    };

    let error = Client::connect(&config)
        .await
        .expect_err("nothing serves the token endpoint");

    assert_eq!(
        error.to_string(),
        format!(
            "the token endpoint cannot be reached: error sending request for url (http://{address}/oauth2/token)"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_whose_caller_named_an_empty_key_is_refused_and_sends_nothing() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        responded(b"never"),
    ])]);
    let client = client(&fake, issuing());

    let failure = client
        .start(create().idempotency_key(String::new()))
        .await
        .expect_err("a key that is empty is no key");

    assert_eq!(failure.code(), OutcomeCode::Rejected);
    assert_eq!(failure.executed(), Executed::No);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::InvalidRequest {
            detail: format!("the idempotency key of `{OP}` is empty")
        })
    );
    assert_eq!(fake.headers().len(), 0, "no header was written");
}

#[tokio::test(start_paused = true)]
async fn a_call_that_names_no_key_is_sent_with_none_and_a_generated_one_is_sent_as_it_is() {
    let fake = FakeGateway::answering(vec![
        Answer::Silent(vec![accepted(call_id(), at(DEADLINE))]),
        Answer::Silent(vec![accepted(call_id(), at(DEADLINE))]),
    ]);
    let client = client(&fake, issuing());

    let _plain = client.start(create()).await.expect("accepted");
    let generated = create().generating_a_missing_key();
    let key = generated.clone().header().idempotency_key;
    let _keyed = client.start(generated).await.expect("accepted");

    let headers = fake.headers();
    assert_eq!(headers[0].idempotency_key, "");
    assert_eq!(headers[1].idempotency_key, key);
}

fn keyed() -> Call {
    create()
        .idempotency_key("order-17".to_owned())
        .deduplicating_on_its_key()
}

#[tokio::test(start_paused = true)]
async fn a_call_with_a_named_key_and_no_marking_is_never_submitted_again_whatever_broke() {
    let breaks = [
        Answer::Closing(Vec::new()),
        Answer::Silent(Vec::new()),
        Answer::Closing(vec![moved("DRAINING")]),
        Answer::Refused(Code::Unavailable, "restarting"),
    ];
    for broken in breaks {
        let fake = FakeGateway::answering(vec![
            broken,
            Answer::Closing(vec![
                accepted(call_id(), at(DEADLINE)),
                responded(b"twice!"),
            ]),
        ]);

        let failure = within_real_time(
            "a call that broke ends instead of being waited on for ever",
            client(&fake, issuing()).start(create().idempotency_key("order-17".to_owned())),
        )
        .await
        .expect_err("the op may not read the key: no resubmission");

        assert_eq!(failure.executed(), Executed::Unknown);
        assert_eq!(fake.headers().len(), 1, "one CallHeader was ever written");
    }
}

/// A client whose wall clock follows the paused time of the test, and whose backoff waits `wait`.
fn client_waiting(fake: &Arc<FakeGateway>, wait: Duration) -> Client {
    client_with_tokens_waiting(fake, issuing(), wait)
}

/// [`client_waiting`] whose tokens come from `tokens`.
fn client_with_tokens_waiting(
    fake: &Arc<FakeGateway>,
    tokens: TokenSource,
    wait: Duration,
) -> Client {
    let credentials = Credentials::ClientSecret {
        client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    };
    let started = Instant::now();
    Client::over(Arc::new(
        Gateway::new(
            fake.rpcs(),
            ClientTokens::new(credentials, tokens, &Time::runtime()),
            ReconnectBackoff::drawn_by(Arc::new(move |_window| wait)),
            Time::runtime().with_wall(move || at(NOW) + started.elapsed()),
        )
        .with_bounds(Bounds::default().attempt(Duration::from_secs(3600))),
    ))
}

/// A token the endpoint issues, which lives for `seconds`.
fn issued(token: &str, seconds: u64) -> EndpointAnswer {
    EndpointAnswer {
        status: 200,
        body: format!(r#"{{"access_token": "{token}", "expires_in": {seconds}}}"#).into_bytes(),
    }
}

/// A token source that answers each ask with the next of `answers`, and the number of asks it was given.
fn answering_in_turn(
    answers: Vec<Result<EndpointAnswer, TokenError>>,
) -> (TokenSource, Arc<std::sync::atomic::AtomicUsize>) {
    let queue = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::from(
        answers,
    )));
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let source = TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(move |_form| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let answer = queue
                .lock()
                .expect("the test's own answers")
                .pop_front()
                .unwrap_or(Err(TokenError::UnexpectedStatus { status: 500 }));
            Box::pin(async move { answer })
        }),
    };
    (source, asked)
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_whose_stream_closed_before_accepted_is_submitted_again_with_its_key_and_attaches()
 {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let client = client(&fake, issuing());

    let attachment = client
        .start(keyed())
        .await
        .expect("the resubmission is accepted");

    let Attachment::Running(handle) = attachment else {
        panic!("the call was still running");
    };
    assert!(
        handle.attached(),
        "the resubmission joined the call by its key"
    );
    assert_eq!(handle.call_id(), call_id());
    let keys: Vec<String> = fake
        .headers()
        .into_iter()
        .map(|header| header.idempotency_key)
        .collect();
    assert_eq!(keys, vec!["order-17", "order-17"]);
    assert_eq!(fake.attachments().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_a_draining_node_moved_before_accepting_it_is_submitted_again() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(vec![moved("DRAINING")]),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let client = client(&fake, issuing());

    let completion = client.call(keyed()).await;

    assert_eq!(completion, Completion::Response(b"once".to_vec()));
    assert_eq!(fake.headers().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_whose_stream_stayed_silent_past_the_window_is_not_submitted_again() {
    let fake = FakeGateway::answering(vec![
        Answer::Silent(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let client = client(&fake, issuing());
    let silence = KEEPALIVE_INTERVAL * MISSED_KEEPALIVES;

    let failure = within_real_time(
        "a silent stream is called broken instead of being waited on for ever",
        client.start(keyed()),
    )
    .await
    .expect_err("the silence outlasted the window of resubmission");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Silent {
                without_a_frame: silence
            }
        })
    );
    assert_eq!(fake.headers().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_whose_rpc_the_gateway_refuses_transiently_is_submitted_again_and_one_refused_for_good_is_not()
 {
    let transient = FakeGateway::answering(vec![
        Answer::Refused(Code::Unavailable, "restarting"),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let refused = FakeGateway::answering(vec![
        Answer::Refused(Code::PermissionDenied, "no"),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"twice!"),
        ]),
    ]);

    let completed = client(&transient, issuing()).call(keyed()).await;
    let failure = client(&refused, issuing())
        .start(keyed())
        .await
        .expect_err("the refusal is final");

    assert_eq!(completed, Completion::Response(b"once".to_vec()));
    assert_eq!(transient.headers().len(), 2);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Rpc {
                code: RpcCode::PermissionDenied,
                message: "no".to_owned()
            }
        })
    );
    assert_eq!(refused.headers().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_unkeyed_call_no_node_ever_received_ends_unavailable_and_not_executed() {
    let fake = FakeGateway::answering(vec![
        Answer::NeverWrittenSaying("the node could not be reached"),
        Answer::NeverWrittenSaying("the node could not be reached"),
    ]);

    let failure = client(&fake, issuing())
        .start(create())
        .await
        .expect_err("no node was reached");

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::No);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_every_sending_of_which_was_never_written_ends_not_executed() {
    let fake = FakeGateway::answering(
        (0..8)
            .map(|_sending| Answer::NeverWrittenSaying("the node could not be reached"))
            .collect(),
    );

    let failure = client(&fake, issuing())
        .start(keyed())
        .await
        .expect_err("no node was reached");

    assert_eq!(fake.headers().len(), 8, "four submissions of two sendings");
    assert_eq!(failure.executed(), Executed::No);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_one_submission_of_which_may_have_been_written_never_ends_not_executed() {
    let fake = FakeGateway::answering(
        std::iter::once(Answer::Closing(Vec::new()))
            .chain(
                (0..6).map(|_sending| Answer::NeverWrittenSaying("the node could not be reached")),
            )
            .collect(),
    );

    let failure = client(&fake, issuing())
        .start(keyed())
        .await
        .expect_err("the first submission broke and no other reached a node");

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unknown);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_is_submitted_four_times_at_most_and_then_reports_the_last_break() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(Vec::new()),
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![moved("DRAINING")]),
        Answer::Closing(vec![accepted(call_id(), at(DEADLINE)), responded(b"fifth")]),
    ]);
    let client = client(&fake, issuing());

    let failure = client
        .start(keyed())
        .await
        .expect_err("every submission broke");

    assert_eq!(fake.headers().len(), 4, "the call and three resubmissions");
    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Moved {
                reason: "DRAINING".to_owned()
            }
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_resubmission_that_was_cut_too_is_submitted_once_more() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let client = client(&fake, issuing());

    let completion = client.call(keyed()).await;

    assert_eq!(completion, Completion::Response(b"once".to_vec()));
    assert_eq!(fake.headers().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_call_keyed_by_its_request_is_submitted_again_and_one_whose_empty_key_was_named_is_not() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let client = client(&fake, issuing());

    let completion = client.call(create().keyed_by_its_request()).await;

    assert_eq!(completion, Completion::Response(b"once".to_vec()));
    assert_eq!(fake.headers().len(), 2);
    assert_eq!(fake.headers()[1].idempotency_key, "");
}

#[tokio::test(start_paused = true)]
async fn a_resubmission_the_node_answers_with_a_conflict_or_an_expired_result_reaches_the_caller_as_it_is()
 {
    for code in [OutcomeCode::IdempotencyConflict, OutcomeCode::ResultExpired] {
        let fake = FakeGateway::answering(vec![
            Answer::Closing(Vec::new()),
            Answer::Closing(vec![failed(code, Executed::No)]),
        ]);

        let attachment = client(&fake, issuing())
            .start(keyed())
            .await
            .expect("the node answered the resubmission");

        let Attachment::Ended(Completion::Failed(failure)) = attachment else {
            panic!("the call ended with the node's answer");
        };
        assert_eq!(failure.code(), code);
        assert_eq!(fake.headers().len(), 2, "{code:?} is not resubmitted again");
    }
}

#[tokio::test(start_paused = true)]
async fn a_resubmission_waits_the_backoff_window_and_asks_for_what_is_left_of_the_callers_timeout()
{
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let client = client_waiting(&fake, Duration::from_secs(3));
    let timeout = CallTimeout::try_from(Duration::from_secs(10)).expect("positive");

    client
        .start(keyed().timeout(timeout))
        .await
        .expect("accepted");

    let timeouts: Vec<_> = fake
        .headers()
        .into_iter()
        .map(|header| header.timeout)
        .collect();
    assert_eq!(
        timeouts,
        vec![
            Some(prost_types::Duration {
                seconds: 10,
                nanos: 0
            }),
            Some(prost_types::Duration {
                seconds: 9,
                nanos: 900_000_000
            })
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_whose_timeout_passes_while_it_waits_to_be_submitted_again_is_not_and_ends_with_it()
 {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![accepted(call_id(), at(DEADLINE)), responded(b"late")]),
    ]);
    let client = client_waiting(&fake, Duration::from_millis(100));
    let timeout = CallTimeout::try_from(Duration::from_millis(50)).expect("positive");
    let started = Instant::now();

    let failure = client
        .start(keyed().timeout(timeout))
        .await
        .expect_err("the deadline passed");

    assert_eq!(failure.interruption(), Some(&Interruption::DeadlinePassed));
    assert_eq!(
        started.elapsed(),
        Duration::from_millis(50),
        "the call ended with its timeout, not after the backoff"
    );
    assert_eq!(fake.headers().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_whose_resubmission_is_never_answered_ends_with_its_timeout() {
    let fake = FakeGateway::answering(vec![Answer::Closing(Vec::new()), Answer::NeverAnswers]);
    let client = client_waiting(&fake, Duration::from_secs(3));
    let limit = CallTimeout::try_from(Duration::from_secs(10)).expect("positive");

    let failure = within_real_time(
        "the call ends with its timeout instead of waiting for the rpc for ever",
        client.start(keyed().timeout(limit)),
    )
    .await
    .expect_err("the deadline passed");

    assert_eq!(failure.interruption(), Some(&Interruption::DeadlinePassed));
    assert_eq!(fake.headers().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_whose_first_submission_no_node_answers_is_submitted_again_on_a_fresh_connection_and_served_once()
 {
    let fake = FakeGateway::answering(vec![
        Answer::NeverAnswers,
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let client = client(&fake, issuing());
    let started = Instant::now();

    let completion = client.call(keyed()).await;

    assert_eq!(completion, Completion::Response(b"once".to_vec()));
    assert_eq!(fake.headers().len(), 2);
    assert_eq!(
        fake.abandonments(),
        1,
        "the connection that never answered is given up, and the resubmission takes a new one"
    );
    assert!(
        started.elapsed() >= Duration::from_secs(10),
        "the first submission was given up at the attempt bound"
    );
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_whose_stream_broke_gives_up_the_connection_the_stream_was_opened_on_and_no_other()
 {
    use crate::channel::Generation;
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ])
    .opening_on(Generation::named(7));

    client(&fake, issuing()).call(keyed()).await;

    assert_eq!(
        fake.abandoned(),
        vec![Some(Generation::named(7))],
        "the break names the connection of the stream that broke, so a connection made since is kept"
    );
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_submitted_again_after_any_break_takes_a_fresh_connection() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);

    client(&fake, issuing()).call(keyed()).await;

    assert_eq!(fake.abandonments(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_a_node_refuses_with_the_words_of_silence_is_not_taken_for_silence_and_its_connection_is_given_up()
 {
    let fake = FakeGateway::answering(vec![
        Answer::Refused(
            Code::Unavailable,
            "no node answered within the bound of an attempt",
        ),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);

    let completion = client(&fake, issuing()).call(keyed()).await;

    assert_eq!(completion, Completion::Response(b"once".to_vec()));
    assert_eq!(
        fake.abandonments(),
        1,
        "only an attempt the sdk gave up on the bound has given its connection up already; a node's words are no proof of it"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unkeyed_call_whose_first_submission_no_node_answers_ends_unavailable_unknown_and_is_never_submitted_again()
 {
    let fake = FakeGateway::answering(vec![
        Answer::NeverAnswers,
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"twice!"),
        ]),
    ]);
    let started = Instant::now();

    let failure = client(&fake, issuing())
        .start(create())
        .await
        .expect_err("no node answered");

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(fake.headers().len(), 1);
    assert_eq!(started.elapsed(), Duration::from_secs(10));
}

fn delayed(millis: u64, answer: Answer) -> Answer {
    Answer::Delayed(Duration::from_millis(millis), Box::new(answer))
}

#[tokio::test(start_paused = true)]
async fn a_resubmission_is_written_one_instant_before_the_window_closes_and_not_at_it() {
    for (breaks_at, headers) in [(59_899, 2), (59_900, 1)] {
        let fake = FakeGateway::answering(vec![
            delayed(breaks_at, Answer::Closing(Vec::new())),
            Answer::Closing(vec![
                accepted_attaching(call_id(), at(DEADLINE)),
                responded(b"once"),
            ]),
        ]);
        let client = client_waiting(&fake, Duration::from_secs(1));

        let answered = within_real_time("the call ends", client.start(keyed())).await;

        assert_eq!(fake.headers().len(), headers, "broke at {breaks_at} ms");
        if headers == 1 {
            let failure = answered.expect_err("the window closed before the backoff ended");
            assert_eq!(failure.code(), OutcomeCode::Unavailable);
            assert_eq!(failure.executed(), Executed::Unknown);
            assert_eq!(
                failure.interruption(),
                Some(&Interruption::BeforeAccepted {
                    cause: StreamBroken::Closed
                })
            );
        } else {
            assert!(answered.is_ok(), "the resubmission was accepted");
        }
    }
}

/// The backoff windows are 100 ms after the first break and 200 ms after the second, so a second submission
/// that starts 100 ms after the first and breaks after `held` leaves the third one due at 300 ms plus `held`
/// after the first submission: before the window of 60 s from the first submission closes when `held` is
/// under 59.7 s, and before the window of 60 s from the second submission closes when it is under 59.8 s.
fn broken_twice_the_second_time_after(held_millis: u64) -> Arc<FakeGateway> {
    FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        delayed(held_millis, Answer::Closing(Vec::new())),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ])
}

#[tokio::test(start_paused = true)]
async fn the_window_is_measured_from_the_first_submission_and_not_from_each_break() {
    let fake = broken_twice_the_second_time_after(59_750);
    let client = client_waiting(&fake, Duration::from_secs(1));

    let failure = within_real_time("the call ends", client.start(keyed()))
        .await
        .expect_err(
            "the third submission would start 60.05 s after the first, which is 59.95 s after the second",
        );

    assert_eq!(fake.headers().len(), 2);
    assert_eq!(failure.code(), OutcomeCode::Unavailable);
}

#[tokio::test(start_paused = true)]
async fn a_third_submission_due_just_inside_the_window_from_the_first_is_made() {
    let fake = broken_twice_the_second_time_after(59_650);
    let client = client_waiting(&fake, Duration::from_secs(1));

    let attachment = within_real_time("the call ends", client.start(keyed()))
        .await
        .expect("the third submission starts 59.95 s after the first");

    let Attachment::Running(handle) = attachment else {
        panic!("the call was still running");
    };
    assert_eq!(fake.headers().len(), 3);
    assert_eq!(handle.call_id(), call_id());
}

#[tokio::test(start_paused = true)]
async fn a_call_with_the_longest_timeout_that_can_be_built_is_resubmitted_without_panicking() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let client = client_waiting(&fake, Duration::from_secs(1));
    let longest = CallTimeout::try_from(Duration::from_secs(i64::MAX.unsigned_abs()))
        .expect("the longest protobuf duration");

    let completion = client.call(keyed().timeout(longest)).await;

    assert_eq!(completion, Completion::Response(b"once".to_vec()));
    assert_eq!(fake.headers().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn an_rpc_refusal_is_submitted_again_only_when_it_is_unavailable() {
    let refused = [
        Code::Cancelled,
        Code::Unknown,
        Code::InvalidArgument,
        Code::DeadlineExceeded,
        Code::NotFound,
        Code::AlreadyExists,
        Code::PermissionDenied,
        Code::ResourceExhausted,
        Code::FailedPrecondition,
        Code::Aborted,
        Code::OutOfRange,
        Code::Unimplemented,
        Code::Internal,
        Code::DataLoss,
    ];
    for code in refused {
        let fake = FakeGateway::answering(vec![
            Answer::Refused(code, "no"),
            Answer::Closing(vec![
                accepted(call_id(), at(DEADLINE)),
                responded(b"twice!"),
            ]),
        ]);

        let failure = client(&fake, issuing())
            .start(keyed())
            .await
            .expect_err("the refusal reaches the caller");

        assert_eq!(
            failure.interruption(),
            Some(&Interruption::BeforeAccepted {
                cause: StreamBroken::Rpc {
                    code: RpcCode::of(code),
                    message: "no".to_owned()
                }
            }),
            "{code:?}"
        );
        assert_eq!(fake.headers().len(), 1, "{code:?} is not submitted again");
    }
}

#[tokio::test(start_paused = true)]
async fn a_resubmission_repeats_everything_the_first_submission_said_but_the_timeout() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let client = client_waiting(&fake, Duration::from_secs(3));
    let call = keyed()
        .timeout(CallTimeout::try_from(Duration::from_secs(10)).expect("positive"))
        .on_behalf_of("user.jwt".parse().expect("a user token"))
        .target_group("billing".parse().expect("a group"))
        .metadata("trace-hint".parse().expect("a name"), "x".to_owned())
        .request_type("acme.orders.v1.CreateOrder".to_owned());

    client.start(call).await.expect("accepted");

    let headers = fake.headers();
    assert_eq!(headers.len(), 2);
    let first = headers[0].clone();
    assert_eq!(first.on_behalf_of, "user.jwt");
    assert_eq!(first.target_group, "billing");
    assert_eq!(first.idempotency_key, "order-17");
    let mut second = headers[1].clone();
    assert_ne!(second.timeout, first.timeout);
    second.timeout = first.timeout;
    assert_eq!(second, first);
}
fn reason() -> CancelReason {
    CancelReason::try_from("the user aborted".to_owned()).expect("a reason")
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_call_by_its_op_and_key_names_both_and_answers_the_call_id_the_gateway_found()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(Vec::new()).reporting(vec![Ok(CallStatus {
        call_id: CALL.to_owned(),
        op: OP.to_owned(),
        state: CallState::Completed.into(),
        cancel_requested: true,
        ..CallStatus::default()
    })]);
    let client = client(&fake, issuing());

    let snapshot = client
        .cancel_by_key(
            OP.parse().expect("an op id"),
            "order-17".to_owned(),
            reason(),
        )
        .await?;

    assert_eq!(snapshot.call_id(), call_id());
    assert!(snapshot.cancel_requested());
    assert_eq!(
        fake.cancels(),
        vec![CancelRequest {
            selector: Some(cancel_request::Selector::Key(KeySelector {
                op: OP.to_owned(),
                idempotency_key: "order-17".to_owned(),
            })),
            reason: "the user aborted".to_owned(),
            on_behalf_of: String::new(),
        }]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_cancel_by_key_that_finds_no_call_the_caller_may_cancel_answers_not_found_and_asks_once()
{
    let fake =
        FakeGateway::answering(Vec::new()).reporting(vec![Err((Code::NotFound, "unknown call"))]);
    let client = client(&fake, issuing());

    let failed = client
        .cancel_by_key(
            OP.parse().expect("an op id"),
            "order-17".to_owned(),
            reason(),
        )
        .await
        .expect_err("no call holds the key for this caller");

    assert_eq!(
        failed,
        RpcFailed::Refused {
            code: RpcCode::NotFound,
            message: "unknown call".to_owned()
        }
    );
    assert_eq!(fake.cancels().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_cancel_by_key_a_node_does_not_serve_answers_unimplemented_and_is_not_asked_another_way()
{
    let fake = FakeGateway::answering(Vec::new())
        .reporting(vec![Err((Code::Unimplemented, "cancel by key"))]);
    let client = client(&fake, issuing());

    let failed = client
        .cancel_by_key(
            OP.parse().expect("an op id"),
            "order-17".to_owned(),
            reason(),
        )
        .await
        .expect_err("the node lists no such capability");

    assert_eq!(
        failed,
        RpcFailed::Refused {
            code: RpcCode::Unimplemented,
            message: "cancel by key".to_owned()
        }
    );
    assert_eq!(fake.cancels().len(), 1, "no fallback to a call id");
    assert_eq!(fake.reads.lock().expect("reads").len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_protocol_violation_on_the_second_submission_ends_the_call_and_is_not_submitted_a_third_time()
 {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![progress(), accepted(call_id(), at(DEADLINE))]),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"third"),
        ]),
    ]);
    let client = client_waiting(&fake, Duration::from_secs(3));

    let failure = within_real_time(
        "a violation ends the call instead of waiting for ever",
        client.start(keyed()),
    )
    .await
    .expect_err("progress on a call that was not accepted is no call");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(ProtocolViolation::BeforeAccepted {
            frame: ServerFrameKind::Progress
        }))
    );
    assert_eq!(fake.headers().len(), 2, "no third CallHeader was written");
}

#[tokio::test(start_paused = true)]
async fn a_call_dropped_while_it_waits_to_be_submitted_again_writes_no_further_header() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let wait = Duration::from_secs(3);
    let client = client_waiting(&fake, wait);

    let dropped = timeout(Duration::from_millis(50), client.start(keyed())).await;
    sleep(wait * 10).await;

    assert!(dropped.is_err(), "the caller gave up during the backoff");
    assert_eq!(
        fake.headers().len(),
        1,
        "the backoff passed ten times over after the future was dropped, and nothing was written for it"
    );
}

fn announce() -> Call {
    Call::of(
        "acme.broadcast.v1.Notices/Announce"
            .parse()
            .expect("the test's own op id"),
        b"the notice".to_vec(),
    )
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_call_collects_every_branch_with_the_call_level_outcome() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        branch(branch_result("east", b"one")),
        decided(b"one", vec![branch_result("east", b"one")]),
    ])]);
    let client = client(&fake, issuing());

    let collected = client.broadcast(announce()).await;

    assert_eq!(
        collected,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![BranchResult::new(
                "east",
                Completion::Response(b"one".to_vec())
            )]
        )
    );
    assert_eq!(fake.headers().len(), 1, "the call was submitted once");
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_the_node_refuses_fails_to_start_with_its_outcome() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![failed(
        OutcomeCode::NoResponders,
        Executed::No,
    )])]);
    let client = client(&fake, issuing());

    let failure = client
        .start_broadcast(announce())
        .await
        .expect_err("a refused broadcast has no branches to wait on");

    assert_eq!(failure.code(), OutcomeCode::NoResponders);
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_the_node_refuses_collects_the_failure_and_no_branch() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![failed(
        OutcomeCode::NoResponders,
        Executed::No,
    )])]);
    let client = client(&fake, issuing());

    let collected = client.broadcast(announce()).await;

    assert_eq!(collected.branches(), &[]);
    assert!(matches!(
        collected.outcome(),
        Completion::Failed(failure) if failure.code() == OutcomeCode::NoResponders
    ));
}

#[tokio::test(start_paused = true)]
async fn a_gateway_that_sends_a_branch_before_it_accepted_a_broadcast_breaks_the_protocol() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        branch(branch_result("east", b"one")),
        accepted(call_id(), at(DEADLINE)),
    ])]);
    let client = client(&fake, issuing());

    let failure = client
        .start_broadcast(announce())
        .await
        .expect_err("a branch of a call that was not accepted is no call");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(ProtocolViolation::BeforeAccepted {
            frame: ServerFrameKind::Branch
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_gateway_that_decides_a_broadcast_it_never_accepted_breaks_the_protocol() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![decided(
        b"one",
        vec![branch_result("east", b"one")],
    )])]);
    let client = client(&fake, issuing());

    let failure = client
        .start_broadcast(announce())
        .await
        .expect_err("a decision before an accepted call is no call to hold");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::CompletedBeforeAccepted
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_started_broadcast_answers_a_handle_that_yields_its_branches() -> Result<(), Failure> {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        branch(branch_result("east", b"one")),
        decided(b"one", vec![branch_result("east", b"one")]),
    ])]);
    let client = client(&fake, issuing());

    let mut handle = client.start_broadcast(announce()).await?;
    let first = handle.next_branch().await;

    assert_eq!(handle.call_id(), call_id());
    assert_eq!(
        first,
        Some(BranchResult::new(
            "east",
            Completion::Response(b"one".to_vec())
        ))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_call_that_reports_hands_the_progress_of_the_call_to_the_observer_in_order() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        progress_of(Some(10), "reading", None),
        progress_of(Some(60), "writing", None),
        responded(b"the response"),
    ])]);
    let client = client(&fake, issuing());
    let mut reports = Vec::new();

    let completion = client
        .call_reporting(create(), |report| reports.push(report))
        .await;

    assert_eq!(completion, Completion::Response(b"the response".to_vec()));
    assert_eq!(
        reports,
        vec![
            ProgressReport::new(Some(10), "reading", None),
            ProgressReport::new(Some(60), "writing", None)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_whose_token_cannot_be_fetched_for_its_resubmission_ends_with_the_break_of_the_submission_it_made()
 {
    let fake = FakeGateway::answering(vec![Answer::Delayed(
        Duration::from_secs(1),
        Box::new(Answer::Closing(Vec::new())),
    )]);
    let (tokens, asked) = answering_in_turn(vec![
        Ok(issued("at-1", 1)),
        Err(TokenError::UnexpectedStatus { status: 503 }),
    ]);
    let client = client_with_tokens_waiting(&fake, tokens, Duration::from_secs(1));

    let failure = within_real_time(
        "a call that broke ends instead of being waited on for ever",
        client.start(keyed()),
    )
    .await
    .expect_err("the resubmission has no token to carry");

    assert_eq!(
        (failure.code(), failure.executed(), failure.interruption()),
        (
            OutcomeCode::Unavailable,
            Executed::Unknown,
            Some(&Interruption::BeforeAccepted {
                cause: StreamBroken::Closed
            })
        ),
        "the first submission may have been admitted, and nothing said it was not"
    );
    assert_eq!(fake.headers().len(), 1, "one CallHeader was ever written");
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn a_resubmission_the_gateway_refuses_as_unauthenticated_carries_a_renewed_token_and_attaches()
 {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Refused(Code::Unauthenticated, "the token expired"),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"once"),
        ]),
    ]);
    let (tokens, asked) = answering_in_turn(vec![Ok(issued("at-1", 900)), Ok(issued("at-2", 900))]);
    let client = client_with_tokens_waiting(&fake, tokens, Duration::from_secs(1));

    let completion = client.call(keyed()).await;

    assert_eq!(completion, Completion::Response(b"once".to_vec()));
    let keys: Vec<String> = fake
        .headers()
        .into_iter()
        .map(|header| header.idempotency_key)
        .collect();
    assert_eq!(keys, vec!["order-17", "order-17", "order-17"]);
    assert_eq!(fake.tokens(), vec!["at-1", "at-1", "at-2"]);
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn a_keyed_call_reaches_the_network_at_most_twelve_times_three_for_each_of_four_submissions()
{
    let one_submission = || {
        [
            Answer::Refused(Code::Unauthenticated, "the token expired"),
            Answer::NeverWritten,
            Answer::Closing(Vec::new()),
        ]
    };
    let fake = FakeGateway::answering(
        (0..4)
            .flat_map(|_submission| one_submission())
            .chain([Answer::Closing(vec![
                accepted_attaching(call_id(), at(DEADLINE)),
                responded(b"never asked"),
            ])])
            .collect(),
    );
    let (tokens, asked) = answering_in_turn(
        (1..=5)
            .map(|number| Ok(issued(&format!("at-{number}"), 900)))
            .collect(),
    );
    let client = client_with_tokens_waiting(&fake, tokens, Duration::from_secs(1));

    let failure = within_real_time(
        "a call that every sending fails ends instead of being waited on for ever",
        client.start(keyed()),
    )
    .await
    .expect_err("no sending of the call is accepted");

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(
        fake.tokens(),
        vec![
            "at-1", "at-2", "at-2", "at-2", "at-3", "at-3", "at-3", "at-4", "at-4", "at-4", "at-5",
            "at-5"
        ],
        "twelve sendings, and the token renewed once in each submission"
    );
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 5);
}

#[tokio::test(start_paused = true)]
async fn a_resubmission_the_gateway_refuses_as_unauthenticated_twice_reaches_the_caller_and_is_not_tried_again()
 {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Refused(Code::Unauthenticated, "the token expired"),
        Answer::Refused(Code::Unauthenticated, "the renewed token too"),
        Answer::Closing(vec![
            accepted_attaching(call_id(), at(DEADLINE)),
            responded(b"never asked"),
        ]),
    ]);
    let (tokens, asked) = answering_in_turn(vec![Ok(issued("at-1", 900)), Ok(issued("at-2", 900))]);
    let client = client_with_tokens_waiting(&fake, tokens, Duration::from_secs(1));

    let failure = within_real_time(
        "a refused call ends instead of being waited on for ever",
        client.start(keyed()),
    )
    .await
    .expect_err("the gateway refused the renewed token too");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Rpc {
                code: RpcCode::Unauthenticated,
                message: "the renewed token too".to_owned()
            }
        })
    );
    assert_eq!(
        fake.headers().len(),
        3,
        "the fourth answer was never asked for"
    );
    assert_eq!(fake.tokens(), vec!["at-1", "at-1", "at-2"]);
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn a_cancel_by_key_whose_answer_was_lost_is_asked_once_by_the_sdk_and_again_only_by_the_caller_with_the_same_key()
 {
    let fake = FakeGateway::answering(Vec::new()).reporting(vec![
        Err((Code::Unavailable, "the answer was lost")),
        Ok(CallStatus {
            call_id: CALL.to_owned(),
            op: OP.to_owned(),
            state: CallState::Completed.into(),
            cancel_requested: true,
            ..CallStatus::default()
        }),
    ]);
    let client = client(&fake, issuing());

    let lost = client
        .cancel_by_key(
            OP.parse().expect("an op id"),
            "order-17".to_owned(),
            reason(),
        )
        .await
        .expect_err("the answer was lost");
    let asked_by_the_sdk = fake.cancels().len();
    let again = client
        .cancel_by_key(
            OP.parse().expect("an op id"),
            "order-17".to_owned(),
            reason(),
        )
        .await
        .expect("the caller asks again");

    assert_eq!(
        lost,
        RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "the answer was lost".to_owned()
        }
    );
    assert_eq!(asked_by_the_sdk, 1, "the sdk never repeats a cancel itself");
    assert_eq!(again.call_id(), call_id());
    assert!(again.cancel_requested());
    let cancels = fake.cancels();
    assert_eq!(cancels.len(), 2);
    assert_eq!(cancels[0], cancels[1], "the same op, key and reason");
}

#[tokio::test(start_paused = true)]
async fn a_call_that_waits_for_one_result_never_lists_the_broadcast_capability() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        responded(b"done"),
    ])])
    .attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        responded(b"done"),
    ])]);
    let client = client(&fake, issuing());

    let first = client.call(create()).await;
    let attachment = client.attach(call_id(), None).await;

    assert_eq!(first, Completion::Response(b"done".to_vec()));
    assert!(matches!(attachment, Ok(Attachment::Running(_))));
    assert_eq!(
        fake.followings(),
        vec![("invoke", Following::Result), ("attach", Following::Result)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_that_breaks_after_acceptance_re_attaches_as_the_handle_that_reads_it_can_follow() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])])
    .attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        responded(b"done"),
    ])]);
    let client = client(&fake, issuing());

    let completion = client.call(create()).await;

    assert_eq!(completion, Completion::Response(b"done".to_vec()));
    assert_eq!(
        fake.followings(),
        vec![("invoke", Following::Result), ("attach", Following::Result)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_lists_the_broadcast_capability_on_its_invoke_and_on_every_re_attach() {
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        branch(branch_result("east", b"one")),
    ])])
    .attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        branch(branch_result("east", b"one")),
        decided(b"one", vec![branch_result("east", b"one")]),
    ])]);
    let client = client(&fake, issuing());

    let collected = client.broadcast(announce()).await;

    assert_eq!(collected.branches().len(), 1);
    assert_eq!(
        fake.followings(),
        vec![
            ("invoke", Following::Branches),
            ("attach", Following::Branches)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_client_attaches_to_a_broadcast_listing_the_broadcast_capability() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        branch(branch_result("east", b"one")),
        decided(b"one", vec![branch_result("east", b"one")]),
    ])]);
    let client = client(&fake, issuing());

    let attachment = client
        .attach_broadcast(call_id(), None)
        .await
        .expect("the running Broadcast is joined");
    let BroadcastAttachment::Running(handle) = attachment else {
        panic!("a running Broadcast is answered a handle, got {attachment:?}");
    };
    let collected = handle.collect().await;

    assert_eq!(
        collected,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![BranchResult::new(
                "east",
                Completion::Response(b"one".to_vec())
            )]
        )
    );
    assert_eq!(fake.followings(), vec![("attach", Following::Branches)]);
}

fn east_and_west() -> Vec<BranchResult> {
    vec![
        BranchResult::new("east", Completion::Response(b"one".to_vec())),
        BranchResult::new("west", Completion::Response(b"two".to_vec())),
    ]
}

fn east_then_west_listed() -> Frame {
    decided(
        b"one",
        vec![branch_result("east", b"one"), branch_result("west", b"two")],
    )
}

async fn attached_broadcast(frames: Vec<Frame>) -> Result<BroadcastAttachment, Failure> {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(frames)]);
    client(&fake, issuing())
        .attach_broadcast(call_id(), None)
        .await
}

#[tokio::test(start_paused = true)]
async fn attaching_to_a_finished_broadcast_for_its_branches_answers_every_branch_the_final_frame_lists()
-> Result<(), Failure> {
    let attachment = attached_broadcast(vec![
        branch(branch_result("west", b"two")),
        branch(branch_result("east", b"one")),
        east_then_west_listed(),
    ])
    .await?;

    let BroadcastAttachment::Ended(collected) = attachment else {
        panic!("a finished Broadcast is answered how it ended, got {attachment:?}");
    };
    assert_eq!(
        collected,
        Collected::new(Completion::Response(b"one".to_vec()), east_and_west())
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_to_a_finished_broadcast_that_sent_no_branch_frame_answers_the_branches_its_final_frame_lists()
-> Result<(), Failure> {
    let attachment = attached_broadcast(vec![east_then_west_listed()]).await?;

    let BroadcastAttachment::Ended(collected) = attachment else {
        panic!("a finished Broadcast is answered how it ended, got {attachment:?}");
    };
    assert_eq!(
        collected,
        Collected::new(Completion::Response(b"one".to_vec()), east_and_west())
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_to_a_finished_broadcast_that_failed_answers_its_branches_with_the_failure()
-> Result<(), Failure> {
    let attachment = attached_broadcast(vec![
        branch(crate::test_support::branch_ended(
            "east",
            OutcomeCode::ResponderFailed,
        )),
        Frame::Final(ostrel_gateway_proto::ostrel::gateway::v1::Final {
            outcome: Some(ostrel_gateway_proto::ostrel::gateway::v1::Outcome {
                code: OutcomeCode::ResponderFailed.into(),
                executed: Executed::Yes.into(),
                ..Default::default()
            }),
            payload: Vec::new(),
            branches: vec![crate::test_support::branch_ended(
                "east",
                OutcomeCode::ResponderFailed,
            )],
        }),
    ])
    .await?;

    let BroadcastAttachment::Ended(collected) = attachment else {
        panic!("a finished Broadcast is answered how it ended, got {attachment:?}");
    };
    assert!(matches!(
        collected.outcome(),
        Completion::Failed(failure) if failure.code() == OutcomeCode::ResponderFailed
    ));
    assert_eq!(collected.branches().len(), 1);
    assert_eq!(collected.branches()[0].group(), "east");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_for_branches_to_a_finished_call_that_has_none_answers_its_outcome()
-> Result<(), Failure> {
    let attachment = attached_broadcast(vec![responded(b"the response")]).await?;

    let BroadcastAttachment::Ended(collected) = attachment else {
        panic!("a finished call is answered how it ended, got {attachment:?}");
    };
    assert_eq!(
        collected,
        Collected::of_outcome(Completion::Response(b"the response".to_vec()))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn attaching_for_branches_to_a_call_that_ended_without_a_decision_fails_with_its_outcome() {
    let failure = attached_broadcast(vec![failed(OutcomeCode::NoResponders, Executed::No)])
        .await
        .expect_err("a call that ended undecided has no branch to follow");

    assert_eq!(failure.code(), OutcomeCode::NoResponders);
}

#[tokio::test(start_paused = true)]
async fn a_finished_broadcast_whose_branch_frame_its_final_frame_does_not_list_breaks_the_protocol()
{
    let failure = attached_broadcast(vec![
        branch(branch_result("north", b"zero")),
        east_then_west_listed(),
    ])
    .await
    .expect_err("a branch the decision does not list is no Broadcast");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::BranchNotInFinal {
                group: "north".to_owned()
            }
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_finished_broadcast_that_sends_one_branch_twice_breaks_the_protocol() {
    let failure = attached_broadcast(vec![
        branch(branch_result("east", b"one")),
        branch(branch_result("east", b"one")),
        east_then_west_listed(),
    ])
    .await
    .expect_err("a branch twice on one stream is no Broadcast");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(ProtocolViolation::BranchRepeated {
            group: "east".to_owned()
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_finished_broadcast_that_accepts_the_call_after_a_branch_breaks_the_protocol_naming_that_frame()
 {
    let failure = attached_broadcast(vec![
        branch(branch_result("east", b"one")),
        accepted(call_id(), at(DEADLINE)),
        east_then_west_listed(),
    ])
    .await
    .expect_err("an accepted call after a branch is no finished Broadcast");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::AcceptedAfterBranch
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_keyed_broadcast_resubmitted_after_a_break_lists_the_broadcast_capability_every_time() {
    let fake = FakeGateway::answering(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            decided(b"one", Vec::new()),
        ]),
    ]);
    let client = client(&fake, issuing());

    let collected = client.broadcast(keyed()).await;

    assert!(matches!(collected.outcome(), Completion::Response(_)));
    assert_eq!(
        fake.followings(),
        vec![
            ("invoke", Following::Branches),
            ("invoke", Following::Branches)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_resubmission_still_opening_its_stream_when_the_window_closes_is_given_up_with_the_break_the_caller_had()
 {
    let fake = FakeGateway::answering(vec![Answer::Closing(Vec::new()), Answer::NeverAnswers]);
    let client = client_waiting(&fake, Duration::from_secs(1));

    let failure = within_real_time(
        "the window bounds a resubmission whose caller gave no timeout",
        client.start(keyed()),
    )
    .await
    .expect_err("the resubmission never opened a stream");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Closed
        })
    );
    assert_eq!(fake.headers().len(), 2);
}

mod on_a_time_source {
    use std::pin::pin;
    use std::task::Poll;

    use super::*;
    use crate::manual_time::{ManualTime, poll_now};
    use crate::time::{Moment, Time, waits};

    /// The first window of the backoff, which a draw above it is cut to.
    const BACKOFF: Duration = Duration::from_millis(100);

    fn client_on(fake: &Arc<FakeGateway>, time: Time, wait: Duration) -> Client {
        let credentials = Credentials::ClientSecret {
            client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
            secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
        };
        Client::over(Arc::new(
            Gateway::new(
                fake.rpcs(),
                ClientTokens::new(credentials, issuing(), &time),
                ReconnectBackoff::drawn_by(Arc::new(move |_window| wait)),
                time,
            )
            .with_bounds(Bounds::default().attempt(Duration::from_secs(3600))),
        ))
    }

    fn accepted_after_a_break() -> Vec<Answer> {
        vec![
            Answer::Closing(Vec::new()),
            Answer::Closing(vec![
                accepted_attaching(call_id(), at(DEADLINE)),
                responded(b"once"),
            ]),
        ]
    }

    #[tokio::test]
    async fn a_resubmission_waits_its_backoff_on_the_source_and_is_written_when_the_source_reaches_it()
     {
        let manual = ManualTime::new();
        let fake = FakeGateway::answering(accepted_after_a_break());
        let client = client_on(&fake, manual.time(), BACKOFF);
        let mut starting = pin!(client.start(keyed()));
        manual
            .driven_until_asleep(&mut starting, waits::RESUBMISSION_BACKOFF, 1)
            .await;
        assert_eq!(
            manual.due(waits::RESUBMISSION_BACKOFF),
            vec![Moment::START + BACKOFF]
        );
        assert_eq!(fake.headers().len(), 1);

        manual.advance(BACKOFF.saturating_sub(Duration::from_nanos(1)));
        assert!(poll_now(&mut starting).is_pending());
        assert_eq!(
            fake.headers().len(),
            1,
            "not written before the backoff ended"
        );
        manual.advance(Duration::from_nanos(1));

        let Poll::Ready(Ok(_attachment)) = poll_now(&mut starting) else {
            panic!("the resubmission was accepted once the backoff ended");
        };
        assert_eq!(fake.headers().len(), 2);
    }

    #[tokio::test]
    async fn a_resubmission_still_opening_when_the_window_closes_is_given_up_with_the_break_the_caller_had()
     {
        let manual = ManualTime::new();
        let fake = FakeGateway::answering(vec![Answer::Closing(Vec::new()), Answer::NeverAnswers]);
        let client = client_on(&fake, manual.time(), Duration::ZERO);
        let mut starting = pin!(client.start(keyed()));
        manual
            .driven_until_asleep(&mut starting, waits::RESUBMISSION_WINDOW, 1)
            .await;
        let closes = Moment::START + Duration::from_secs(60);
        assert_eq!(manual.due(waits::RESUBMISSION_WINDOW), vec![closes]);

        manual.advance(Duration::from_secs(60).saturating_sub(Duration::from_nanos(1)));
        assert!(poll_now(&mut starting).is_pending());
        manual.advance(Duration::from_nanos(1));

        let Poll::Ready(Err(failure)) = poll_now(&mut starting) else {
            panic!("the window closed on a resubmission that never opened");
        };
        assert_eq!(
            failure.interruption(),
            Some(&Interruption::BeforeAccepted {
                cause: StreamBroken::Closed
            })
        );
        assert_eq!(fake.headers().len(), 2);
    }

    #[tokio::test]
    async fn a_keyed_call_whose_resubmission_is_never_answered_ends_when_the_source_reaches_its_timeout()
     {
        let manual = ManualTime::new();
        let fake = FakeGateway::answering(vec![Answer::Closing(Vec::new()), Answer::NeverAnswers]);
        let client = client_on(&fake, manual.time(), BACKOFF);
        let limit = CallTimeout::try_from(Duration::from_secs(10)).expect("positive");
        let mut starting = pin!(client.start(keyed().timeout(limit)));
        manual
            .driven_until_asleep(&mut starting, waits::RESUBMISSION_BACKOFF, 1)
            .await;
        manual.advance(BACKOFF);
        manual
            .driven_until_asleep(&mut starting, waits::CALL_DEADLINE, 1)
            .await;
        assert_eq!(
            manual.due(waits::CALL_DEADLINE),
            vec![Moment::START + Duration::from_secs(10)],
            "the second submission is bounded by what is left of the timeout, which ends ten seconds after the first began"
        );

        manual.advance(
            Duration::from_secs(10)
                .saturating_sub(BACKOFF)
                .saturating_sub(Duration::from_nanos(1)),
        );
        assert!(poll_now(&mut starting).is_pending());
        manual.advance(Duration::from_nanos(1));

        let Poll::Ready(Err(failure)) = poll_now(&mut starting) else {
            panic!("the timeout passed on a resubmission nobody answered");
        };
        assert_eq!(failure.interruption(), Some(&Interruption::DeadlinePassed));
    }
}

fn call_spans(
    exporter: &opentelemetry_sdk::trace::InMemorySpanExporter,
) -> Vec<opentelemetry_sdk::trace::SpanData> {
    exporter
        .get_finished_spans()
        .expect("the exporter is readable")
}

/// What the header of the call a client sent says its context is: the ids of the one span of the call.
fn names_the_span_of(
    header: &ostrel_gateway_proto::ostrel::gateway::v1::CallHeader,
    span: &opentelemetry_sdk::trace::SpanData,
) {
    let trace = header.trace.as_ref().expect("the header carries a context");
    assert_eq!(
        trace.traceparent,
        format!(
            "00-{}-{}-01",
            span.span_context.trace_id(),
            span.span_context.span_id()
        )
    );
}

#[tokio::test(start_paused = true)]
async fn start_sends_its_span_in_the_header_and_the_span_ends_when_the_node_accepted_the_call() {
    let exporter = crate::test_support::recording();
    let fake = FakeGateway::answering(vec![Answer::Silent(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])]);
    let client = client(&fake, issuing());

    let attachment = client.start(create()).await.expect("the call is accepted");

    let spans = call_spans(&exporter);
    assert_eq!(
        spans.len(),
        1,
        "the span ended with the acceptance, the handle still held"
    );
    assert_eq!(spans[0].name, format!("ostrel.call {OP}"));
    names_the_span_of(&fake.headers()[0], &spans[0]);
    assert_eq!(
        crate::test_support::attribute(&spans[0], "ostrel.call_id").as_deref(),
        Some(CALL)
    );
    drop(attachment);
}

#[tokio::test(start_paused = true)]
async fn start_ends_its_span_as_an_error_when_the_node_refused_the_call() {
    let exporter = crate::test_support::recording();
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![failed(
        OutcomeCode::Rejected,
        Executed::No,
    )])]);
    let client = client(&fake, issuing());

    let _ended = client
        .start(create())
        .await
        .expect("the refusal is an answer");

    let spans = call_spans(&exporter);
    assert_eq!(spans.len(), 1);
    names_the_span_of(&fake.headers()[0], &spans[0]);
    assert!(
        matches!(spans[0].status, opentelemetry::trace::Status::Error { .. }),
        "{:?}",
        spans[0].status
    );
}

#[tokio::test(start_paused = true)]
async fn call_sends_its_span_in_the_header_and_the_span_lasts_until_the_result() {
    let exporter = crate::test_support::recording();
    let fake = FakeGateway::answering(vec![Answer::Silent(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])]);
    let client = client(&fake, issuing());
    let mut waiting = Box::pin(client.call(create()));

    let still_waiting = timeout(Duration::from_secs(5), &mut waiting).await;

    assert!(still_waiting.is_err(), "no result came");
    assert_eq!(
        call_spans(&exporter),
        vec![],
        "the span lasts while the call is waited on"
    );
    names_the_span_of_the_running_call(&fake);
    drop(waiting);
    assert_eq!(
        call_spans(&exporter).len(),
        1,
        "a dropped call future ends its span"
    );
}

#[tokio::test(start_paused = true)]
async fn a_re_attach_carries_the_context_the_call_was_submitted_with() {
    let _exporter = crate::test_support::recording();
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])])
    .attaching(vec![Answer::Closing(vec![
        accepted_attaching(call_id(), at(DEADLINE)),
        responded(b"once"),
    ])]);

    let completion = client(&fake, issuing()).call(create()).await;

    assert_eq!(completion, Completion::Response(b"once".to_vec()));
    let submitted = fake.headers()[0].trace.clone();
    assert!(submitted.is_some(), "the call was submitted with a context");
    assert_eq!(
        fake.attachments()
            .iter()
            .map(|header| header.trace.clone())
            .collect::<Vec<_>>(),
        vec![submitted],
        "the re-attach names the span of the call it follows"
    );
}

#[tokio::test(start_paused = true)]
async fn a_plain_attach_carries_the_context_current_where_it_is_made() {
    let _exporter = crate::test_support::recording();
    let fake = FakeGateway::answering(vec![]).attaching(vec![Answer::Closing(vec![
        accepted_attaching(call_id(), at(DEADLINE)),
        responded(b"once"),
    ])]);
    let parent = opentelemetry::Context::new().with_remote_span_context(
        opentelemetry::trace::SpanContext::new(
            opentelemetry::trace::TraceId::from_hex("0af7651916cd43dd8448eb211c80319c")
                .expect("a trace id"),
            opentelemetry::trace::SpanId::from_hex("b7ad6b7169203331").expect("a span id"),
            opentelemetry::trace::TraceFlags::SAMPLED,
            true,
            opentelemetry::trace::TraceState::default(),
        ),
    );
    let _current = parent.attach();

    let attachment = client(&fake, issuing())
        .attach(call_id(), None)
        .await
        .expect("attached");

    drop(attachment);
    let sent = fake.attachments()[0].trace.clone().expect("a context");
    assert_eq!(
        sent.traceparent,
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"
    );
}

fn names_the_span_of_the_running_call(fake: &Arc<FakeGateway>) {
    let trace = fake.headers()[0]
        .trace
        .clone()
        .expect("the header carries a context");
    assert!(trace.traceparent.starts_with("00-"), "{trace:?}");
}

#[tokio::test(start_paused = true)]
async fn call_ends_its_span_with_the_result_and_marks_a_failed_call_an_error() {
    let exporter = crate::test_support::recording();
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        failed(OutcomeCode::Unavailable, Executed::No),
    ])]);
    let client = client(&fake, issuing());

    let completion = client.call(create()).await;

    assert!(
        matches!(completion, Completion::Failed(_)),
        "{completion:?}"
    );
    let spans = call_spans(&exporter);
    assert_eq!(spans.len(), 1);
    names_the_span_of(&fake.headers()[0], &spans[0]);
    assert!(
        matches!(spans[0].status, opentelemetry::trace::Status::Error { .. }),
        "{:?}",
        spans[0].status
    );
}

#[tokio::test(start_paused = true)]
async fn call_ends_its_span_unset_when_the_op_answered() {
    let exporter = crate::test_support::recording();
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        responded(b"done"),
    ])]);
    let client = client(&fake, issuing());

    let completion = client.call(create()).await;

    assert_eq!(completion, Completion::Response(b"done".to_vec()));
    let spans = call_spans(&exporter);
    assert_eq!(spans[0].status, opentelemetry::trace::Status::Unset);
    names_the_span_of(&fake.headers()[0], &spans[0]);
}

#[tokio::test(start_paused = true)]
async fn start_broadcast_sends_its_span_in_the_header_and_ends_it_when_the_node_accepted_the_broadcast()
 {
    let exporter = crate::test_support::recording();
    let fake = FakeGateway::answering(vec![Answer::Silent(vec![accepted(
        call_id(),
        at(DEADLINE),
    )])]);
    let client = client(&fake, issuing());

    let handle = client.start_broadcast(announce()).await.expect("accepted");

    let spans = call_spans(&exporter);
    assert_eq!(spans.len(), 1);
    assert_eq!(
        spans[0].name,
        "ostrel.call acme.broadcast.v1.Notices/Announce"
    );
    names_the_span_of(&fake.headers()[0], &spans[0]);
    drop(handle);
}

#[tokio::test(start_paused = true)]
async fn start_broadcast_marks_a_refused_broadcast_an_error() {
    let exporter = crate::test_support::recording();
    let fake = FakeGateway::answering(vec![Answer::Closing(vec![failed(
        OutcomeCode::NoResponders,
        Executed::No,
    )])]);
    let client = client(&fake, issuing());

    let _refused = client
        .start_broadcast(announce())
        .await
        .expect_err("refused");

    let spans = call_spans(&exporter);
    assert!(matches!(
        spans[0].status,
        opentelemetry::trace::Status::Error { .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn a_submission_the_window_cut_after_its_header_was_written_never_ends_not_executed() {
    let nine = |answer| Answer::Delayed(Duration::from_secs(9), Box::new(answer));
    let fake = FakeGateway::answering(vec![
        nine(Answer::NeverWritten),
        nine(Answer::NeverWritten),
        nine(Answer::NeverWritten),
        nine(Answer::NeverWritten),
        nine(Answer::NeverWritten),
        nine(Answer::NeverWritten),
        Answer::NeverAnswers,
    ]);

    let failure = client(&fake, issuing())
        .start(keyed())
        .await
        .expect_err("the window closed");

    assert_eq!(
        fake.headers().len(),
        7,
        "the seventh sending was written and never answered"
    );
    assert_eq!(failure.executed(), Executed::Unknown, "{failure:?}");
}

#[tokio::test(start_paused = true)]
async fn a_submission_cut_by_the_attempt_bound_ends_unknown() {
    let fake = FakeGateway::answering(vec![
        Answer::NeverWritten,
        Answer::NeverWritten,
        Answer::NeverAnswers,
    ]);
    let failure = client(&fake, issuing())
        .start(keyed())
        .await
        .expect_err("broke");
    assert_eq!(failure.executed(), Executed::Unknown, "{failure:?}");
}

#[tokio::test(start_paused = true)]
async fn a_call_a_sending_of_which_was_answered_unauthenticated_never_ends_not_executed() {
    let fake = FakeGateway::answering(vec![
        Answer::Refused(Code::Unauthenticated, "the token expired"),
        Answer::NeverWritten,
        Answer::NeverWritten,
    ]);
    let failure = client(&fake, issuing())
        .start(create())
        .await
        .expect_err("no node was reached after the renewal");
    assert_eq!(fake.headers().len(), 3);
    assert_eq!(failure.executed(), Executed::Unknown, "{failure:?}");
}
