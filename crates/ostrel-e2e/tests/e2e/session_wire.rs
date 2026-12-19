//! What a node tells a responder on its Session: the registration an invocation was claimed through, the
//! contract's own message types, and the answer to a `Drain`.
//!
//! The responder is a Session written by hand, so a scenario decides every frame it sends.

use std::error::Error;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, Invocation, OutcomeCode as WireCode,
    Register, ResultAck, session_client_frame, session_server_frame,
};
use ostrel_sdk::Completion;

use crate::session::{
    Answer, Session, billing_registration, frame, grant_credits, heartbeat_acked, next_frame,
    open_listing, open_with_welcome, register, result_frame,
};
use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, issue_call, outcome_of, recorded, summed,
    triple, until_attempts_ended,
};
use crate::waiting::until_in;

async fn registered(
    session: &mut Session,
    registration: Register,
) -> Result<String, Box<dyn Error>> {
    match register(session, registration).await? {
        Answer::Registered(registered) => Ok(registered.reg_id),
        Answer::Refused(refused) => {
            Err(format!("the registration was refused: {refused:?}").into())
        }
    }
}

async fn invocation_of(session: &mut Session) -> Result<Invocation, Box<dyn Error>> {
    let frame = next_frame(session).await?;
    let session_server_frame::Frame::Invocation(invocation) = frame else {
        return Err(format!("an invocation was expected, not {frame:?}").into());
    };
    Ok(invocation)
}

#[tokio::test(flavor = "multi_thread")]
async fn one_session_serves_one_op_in_two_registrations_and_each_invocation_names_its_registration()
-> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let (mut session, _welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let first = registered(&mut session, billing_registration("first", "shared")).await?;
    let second = registered(&mut session, billing_registration("second", "shared")).await?;
    grant_credits(&mut session, &first, 1).await?;
    grant_credits(&mut session, &second, 1).await?;
    heartbeat_acked(&mut session).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 2).await?;
    let caller = cluster.client(0).await?;

    let one = accepted(&caller, issue_call("one", LONG_CALL)?).await?;
    let two = accepted(&caller, issue_call("two", LONG_CALL)?).await?;
    let mut delivered = vec![
        invocation_of(&mut session).await?,
        invocation_of(&mut session).await?,
    ];

    let mut named: Vec<&str> = delivered
        .iter()
        .map(|invocation| invocation.reg_id.as_str())
        .collect();
    named.sort_unstable();
    let mut expected = vec![first.as_str(), second.as_str()];
    expected.sort_unstable();
    assert_eq!(
        named, expected,
        "each registration has one credit, so each is sent one invocation and names itself"
    );
    for invocation in &delivered {
        assert_eq!(invocation.op, Invoices::ISSUE);
    }
    for invocation in delivered.drain(..) {
        let attempt = invocation
            .r#ref
            .ok_or("the invocation has no attempt reference")?;
        session.send(result_frame(&attempt, "issued")).await?;
    }
    for handle in [one, two] {
        let completion = bounded("the call ending", GRACE, handle.result()).await?;
        assert!(
            matches!(completion, Completion::Response(_)),
            "{completion:?}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invocation_carries_the_request_and_response_types_of_its_contract() -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let (mut session, _welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let reg_id = registered(&mut session, billing_registration("raw", "raw")).await?;
    grant_credits(&mut session, &reg_id, 1).await?;
    let caller = cluster.client(0).await?;
    let _handle = accepted(&caller, issue_call("typed", LONG_CALL)?).await?;

    let invocation = invocation_of(&mut session).await?;

    assert_eq!(
        (invocation.request_type, invocation.response_type),
        (
            "acme.billing.v1.IssueRequest".to_owned(),
            "acme.billing.v1.Invoice".to_owned()
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_registrations_with_one_reg_ref_are_each_registered_and_answered_with_that_reg_ref()
-> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let (mut session, _welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let mut answered = Vec::new();
    for _registration in 0..2 {
        match register(&mut session, billing_registration("same", "shared")).await? {
            Answer::Registered(registered) => answered.push(registered),
            Answer::Refused(refused) => {
                return Err(format!("the registration was refused: {refused:?}").into());
            }
        }
    }
    let (first, second) = (&answered[0], &answered[1]);
    assert_eq!(
        (first.reg_ref.as_str(), second.reg_ref.as_str()),
        ("same", "same"),
        "each answer carries the reference of the frame it answers"
    );
    assert_ne!(
        first.reg_id, second.reg_id,
        "each is a registration of its own"
    );

    grant_credits(&mut session, &first.reg_id, 1).await?;
    grant_credits(&mut session, &second.reg_id, 1).await?;
    heartbeat_acked(&mut session).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 2).await?;
    let caller = cluster.client(0).await?;
    let one = accepted(&caller, issue_call("one", LONG_CALL)?).await?;
    let two = accepted(&caller, issue_call("two", LONG_CALL)?).await?;
    let mut named = Vec::new();
    let mut attempts = Vec::new();
    for _call in 0..2 {
        let invocation = invocation_of(&mut session).await?;
        named.push(invocation.reg_id.clone());
        attempts.push(
            invocation
                .r#ref
                .ok_or("the invocation has no attempt reference")?,
        );
    }
    // A result is reported only once both invocations were read: the node may acknowledge a result before
    // it sends the other registration's invocation.
    for attempt in &attempts {
        session.send(result_frame(attempt, "issued")).await?;
    }
    named.sort_unstable();
    let mut expected = vec![first.reg_id.clone(), second.reg_id.clone()];
    expected.sort_unstable();
    assert_eq!(named, expected, "each registration claimed one invocation");
    for handle in [one, two] {
        let completion = bounded("the call ending", GRACE, handle.result()).await?;
        assert!(
            matches!(completion, Completion::Response(_)),
            "{completion:?}"
        );
    }
    Ok(())
}

/// A Session whose `Hello` lists `capabilities`, registered for the billing op with room for two invocations
/// and one credit advertised, and the call it will be given queued for it. The caller sends nothing more.
struct Queued {
    cluster: ostrel_e2e::cluster::Cluster,
    session: Session,
    reg_id: String,
    handle: ostrel_sdk::CallHandle,
    call_id: ostrel_gateway_proto::identifiers::CallId,
    welcome_capabilities: Vec<String>,
}

async fn a_call_queued_for_a_session_listing(
    capabilities: &[&str],
) -> Result<Queued, Box<dyn Error>> {
    let cluster = cluster_serving_contracts(1).await?;
    let (mut session, welcome) = open_listing(&cluster.raw_client(0).await?, capabilities).await?;
    let registration = Register {
        capacity: 2,
        ..billing_registration("draining", "draining")
    };
    let reg_id = registered(&mut session, registration).await?;
    grant_credits(&mut session, &reg_id, 1).await?;
    heartbeat_acked(&mut session).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;
    let caller = cluster.client(0).await?;
    let handle = accepted(&caller, issue_call("in-flight", LONG_CALL)?).await?;
    let call_id = handle.call_id();
    Ok(Queued {
        cluster,
        session,
        reg_id,
        handle,
        call_id,
        welcome_capabilities: welcome.capabilities,
    })
}

fn drain() -> ostrel_gateway_proto::ostrel::gateway::v1::SessionClientFrame {
    frame(session_client_frame::Frame::Drain(
        ostrel_gateway_proto::ostrel::gateway::v1::Drain {},
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_lists_drain_ack_is_sent_the_invocation_it_claimed_and_then_drained_and_nothing_after()
-> Test {
    let mut queued = a_call_queued_for_a_session_listing(&["drain_ack", "resume"]).await?;
    assert!(
        queued
            .welcome_capabilities
            .iter()
            .any(|name| name == "drain_ack")
    );

    grant_credits(&mut queued.session, &queued.reg_id, 1).await?;
    queued.session.send(drain()).await?;

    let invocation = invocation_of(&mut queued.session).await?;
    assert!(matches!(
        next_frame(&mut queued.session).await?,
        session_server_frame::Frame::Drained(_)
    ));
    let attempt = invocation
        .r#ref
        .ok_or("the invocation has no attempt reference")?;
    queued
        .session
        .send(result_frame(&attempt, "answered"))
        .await?;
    assert_eq!(
        next_frame(&mut queued.session).await?,
        session_server_frame::Frame::ResultAck(ResultAck {
            r#ref: Some(attempt),
            accepted: true,
            retry: false,
        }),
        "no invocation follows Drained: the next frame is the answer to the result"
    );
    let completion = bounded("the call ending", GRACE, queued.handle.result()).await?;
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&queued.cluster, 0, queued.call_id).await?;
    assert_eq!(status.state(), WireState::Completed);
    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    assert_eq!(outcome_of(&status)?.attempts, 1);

    let caller = queued.cluster.client(0).await?;
    let second = accepted(&caller, issue_call("after-drained", LONG_CALL)?).await?;
    until_in(&queued.cluster, 0, second.call_id(), WireState::Queued).await?;
    grant_credits(&mut queued.session, &queued.reg_id, 1).await?;
    assert_eq!(
        heartbeat_acked(&mut queued.session).await?,
        Vec::new(),
        "the grant came after Drained, and the frames of a Session are served in order: a node that still \
         claimed for it would have sent the queued call before this ack"
    );
    let (mut serving, _welcome) = open_with_welcome(&queued.cluster.raw_client(0).await?).await?;
    let serving_reg = registered(
        &mut serving,
        Register {
            capacity: 1,
            ..billing_registration("serving", "draining")
        },
    )
    .await?;
    grant_credits(&mut serving, &serving_reg, 1).await?;
    let delivered = invocation_of(&mut serving).await?;
    assert_eq!(delivered.reg_id, serving_reg);
    let attempt = delivered
        .r#ref
        .ok_or("the invocation has no attempt reference")?;
    serving.send(result_frame(&attempt, "answered")).await?;
    let completion = bounded("the second call ending", GRACE, second.result()).await?;
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    assert_eq!(
        heartbeat_acked(&mut queued.session).await?,
        Vec::new(),
        "the second call ended OK on the Session that registered after, and the drained one was sent nothing"
    );
    until_attempts_ended(&queued.cluster, "OK", 2.0).await?;
    queued
        .cluster
        .until_reapers_passed(ExpiryKind::AttemptLease)
        .await?;
    for (outcome, expected) in [("OK", 2.0), ("RESPONDER_LOST", 0.0)] {
        assert_eq!(
            summed(
                &queued.cluster,
                "ostrel_attempts_total",
                &[("outcome", outcome)]
            )
            .await?,
            expected,
            "attempts ended {outcome}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_does_not_list_drain_ack_is_sent_no_drained() -> Test {
    let mut queued = a_call_queued_for_a_session_listing(&["resume"]).await?;

    grant_credits(&mut queued.session, &queued.reg_id, 1).await?;
    queued.session.send(drain()).await?;

    let invocation = invocation_of(&mut queued.session).await?;
    let attempt = invocation
        .r#ref
        .ok_or("the invocation has no attempt reference")?;
    queued
        .session
        .send(result_frame(&attempt, "answered"))
        .await?;
    assert_eq!(
        next_frame(&mut queued.session).await?,
        session_server_frame::Frame::ResultAck(ResultAck {
            r#ref: Some(attempt),
            accepted: true,
            retry: false,
        }),
        "the node processes a Session's frames in order, so a Drained would come before this answer"
    );
    Ok(())
}
