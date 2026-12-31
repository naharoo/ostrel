//! A responder at work: the invocations its credits allow, what happens to an attempt whose handler outlives
//! the responder, whose result is acknowledged late or lost, or whose lease the reaper ended.

use std::time::Duration;

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptHeartbeat, CallState as WireState, Executed as WireExecuted, Heartbeat,
    OutcomeCode as WireCode, attempt_state, session_client_frame, session_server_frame,
};
use ostrel_sdk::{Executed, OutcomeCode};

use crate::session::{claimed_by_raw_responder, frame, next_frame, result_frame};
use crate::support::{
    HEARTBEAT_THAT_RENEWS, LONG_CALL, Test, accepted, cluster_with, failed, invoice_of, issue_call,
    on_a_manual_clock, options, outcome_of, recorded, triple, until_call_watched,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_with_two_credits_is_given_two_invocations_at_once_and_the_third_waits_queued_until_one_ends()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            heartbeat_interval: Duration::from_mins(2),
            lease_ttl: Duration::from_mins(6),
            ..Timing::default()
        },
        ..options(3)
    })
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let orders: Vec<String> = ["first", "second", "third"]
        .into_iter()
        .map(|tag| Behaviour::Gate(format!("gate-{tag}")).order_id(tag))
        .collect();
    let mut handles = Vec::new();
    for order in &orders {
        handles.push(accepted(&caller, issue_call(order, LONG_CALL)?).await?);
    }

    let started = until("two handlers starting", GRACE * 2, || async {
        let started: Vec<usize> = orders
            .iter()
            .enumerate()
            .filter(|(_, order)| responder.has_reported(&format!("started {order}")))
            .map(|(index, _)| index)
            .collect();
        (started.len() >= 2).then_some(started)
    })
    .await?;
    let [first, second] = started.as_slice() else {
        return Err(format!("{} handlers started at once, not two", started.len()).into());
    };
    let waiting = 3 - first - second;
    let queued = until("the third call queued", GRACE, || async {
        let status = recorded(&cluster, 2, handles[waiting].call_id())
            .await
            .ok()?;
        (status.state() == WireState::Queued).then_some(status)
    })
    .await?;

    assert_eq!(queued.outcome, None);
    responder
        .exactly(&format!("started {}", orders[waiting]), 0)
        .await?;
    responder
        .release(&format!("gate-{}", ["first", "second", "third"][*first]))
        .await?;
    responder
        .event(
            "the queued call starting once a credit is back",
            &format!("started {}", orders[waiting]),
            GRACE,
        )
        .await?;
    for gate in ["gate-first", "gate-second", "gate-third"] {
        responder.release(gate).await?;
    }
    for (handle, order) in handles.into_iter().zip(&orders) {
        assert_eq!(
            invoice_of(bounded("the result", GRACE, handle.result()).await?)?,
            invoice_number(order)
        );
        responder.exactly(&format!("started {order}"), 1).await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_whose_acknowledgement_was_lost_is_not_sent_again_on_the_session_and_the_next_heartbeat_ack_frees_the_credit()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            heartbeat_interval: HEARTBEAT_THAT_RENEWS,
            ..Timing::default()
        },
        ..options(3)
    })
    .await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let responder = cluster.responder_through(&relay.endpoint(), 1, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let results_before = relay.count(Rpc::Session, Direction::ToNode, "Result")?;
    relay.swallow_next(Rpc::Session, Direction::ToClient, "ResultAck")?;
    let order = Behaviour::Answer.order_id("lost-ack");

    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    let completion = bounded("the result", GRACE, handle.result()).await?;
    let next = bounded(
        "the call after it",
        GRACE * 2,
        caller.call(issue_call("after-the-lost-ack", LONG_CALL)?),
    )
    .await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    assert_eq!(invoice_of(next)?, invoice_number("after-the-lost-ack"));
    assert_eq!(
        relay.swallowed(Rpc::Session, Direction::ToClient, "ResultAck")?,
        1
    );
    assert_eq!(
        relay.count(Rpc::Session, Direction::ToNode, "Result")? - results_before,
        2,
        "one result for each of the two calls"
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    let outcome_status = recorded(&cluster, 2, call_id).await?;
    let outcome = outcome_of(&outcome_status)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 1);
    Ok(())
}

/// Shorter than the ten minutes a call of this scenario may take, so that a clock moved past it ends no call at
/// its deadline.
const LEASE_SHORTER_THAN_A_CALL: Duration = Duration::from_mins(6);

#[tokio::test(flavor = "multi_thread")]
async fn a_result_that_comes_after_the_reaper_ended_the_lease_is_refused_gone_and_the_call_stays_responder_lost()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            lease_ttl: LEASE_SHORTER_THAN_A_CALL,
            ..on_a_manual_clock(3).timing
        },
        ..on_a_manual_clock(3)
    })
    .await?;
    let caller = cluster.client(0).await?;
    let (mut session, handle, attempt) =
        claimed_by_raw_responder(&cluster, &caller, "after-the-reaper").await?;
    let call_id = handle.call_id();
    until_call_watched(&cluster, 0, call_id).await?;

    cluster
        .advance_clock(LEASE_SHORTER_THAN_A_CALL + Duration::from_secs(1))
        .await?;
    let completion = bounded("the lease ending", GRACE, handle.result()).await?;
    session.send(result_frame(&attempt, "INV-late")).await?;
    let answer = next_frame(&mut session).await?;
    session
        .send(frame(session_client_frame::Frame::Heartbeat(Heartbeat {
            in_flight: vec![AttemptHeartbeat {
                r#ref: Some(attempt.clone()),
                progress: None,
            }],
        })))
        .await?;
    let heartbeat_ack = session
        .next(GRACE)
        .await?
        .and_then(|answered| answered.frame)
        .ok_or("the session ended")?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::ResponderLost, Executed::Unknown, "")
    );
    let session_server_frame::Frame::ResultAck(ack) = answer else {
        return Err(format!("the late result was answered {answer:?}").into());
    };
    assert_eq!((ack.accepted, ack.retry), (false, false));
    let session_server_frame::Frame::HeartbeatAck(heartbeat_ack) = heartbeat_ack else {
        return Err(format!("the heartbeat was answered {heartbeat_ack:?}").into());
    };
    let attempt_states: Vec<_> = heartbeat_ack
        .attempts
        .iter()
        .map(|state| (state.r#ref.clone(), state.state()))
        .collect();
    assert_eq!(
        attempt_states,
        [(Some(attempt), attempt_state::State::Gone)],
        "the node holds the attempt no more"
    );
    let status = recorded(&cluster, 2, call_id).await?;
    assert_eq!(status.state(), WireState::Completed);
    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::ResponderLost, WireExecuted::Unknown, "")
    );
    assert_eq!(status.payload, [] as [u8; 0]);
    Ok(())
}
