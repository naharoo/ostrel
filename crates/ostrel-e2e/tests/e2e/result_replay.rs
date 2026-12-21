//! A result a responder reports twice, which is what a responder does that never read the acknowledgement.

use ostrel_contract_fixtures::billing_contract::pb as billing;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, OutcomeCode as WireCode, session_server_frame,
};
use prost::Message as _;

use crate::session::{claimed_by_raw_responder, next_frame, result_frame};
use crate::support::{Test, cluster_serving_contracts, invoice_of, outcome_of, recorded, triple};

#[tokio::test(flavor = "multi_thread")]
async fn a_result_sent_twice_is_accepted_both_times_and_the_call_ends_once_while_another_result_of_the_attempt_is_refused()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let caller = cluster.client(0).await?;
    let (mut session, handle, attempt) =
        claimed_by_raw_responder(&cluster, &caller, "sent-twice").await?;
    let call_id = handle.call_id();

    session.send(result_frame(&attempt, "INV-first")).await?;
    let first = next_frame(&mut session).await?;
    session.send(result_frame(&attempt, "INV-first")).await?;
    let replay = next_frame(&mut session).await?;
    session.send(result_frame(&attempt, "INV-other")).await?;
    let other = next_frame(&mut session).await?;

    let acks: Vec<_> = [first, replay, other]
        .into_iter()
        .map(|answer| {
            let session_server_frame::Frame::ResultAck(ack) = answer else {
                return Err(format!("a result was answered {answer:?}"));
            };
            Ok((ack.accepted, ack.retry))
        })
        .collect::<Result<_, _>>()?;
    assert_eq!(acks, [(true, false), (true, false), (false, false)]);
    assert_eq!(invoice_of(handle.result().await)?, "INV-first");
    let status = recorded(&cluster, 2, call_id).await?;
    let outcome = outcome_of(&status)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 1);
    assert_eq!(
        billing::Invoice::decode(status.payload.as_slice())?.number,
        "INV-first"
    );
    Ok(())
}
