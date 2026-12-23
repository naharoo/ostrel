//! A streaming call whose channels the node that admitted it could not open, on a real Backend: the caller is
//! told the Backend did not confirm the admission, the call stays admitted, the watchdog of its dispatch gives
//! it to a Responder's node, and that node does not tell the Responder of a call it cannot tell whole. The
//! attempt ends with its lease, and the call with it.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::raw_client::call_header;
use ostrel_e2e::wait::GRACE;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Executed, OutcomeCode, SessionServerFrame, invoke_server_frame, session_server_frame,
};

use crate::session::Session;
use crate::stream_capability::{CALLER_WITH_STREAMS, CHAT, streaming_billing};
use crate::stream_invocation::{WINDOW_ITEMS, header_frame, item, serving, windowed};
use crate::support::{
    BILLING_PACKAGE, Test, advance_clock_through_a_reaper_pass, cluster_with, on_a_manual_clock,
    triple, until_logged, with_tokens_out_of_reach_of_the_clock,
};

/// How long a call may be admitted without a dispatch before its watchdog dispatches it.
const DISPATCH_GRACE: Duration = Duration::from_secs(10);

/// How long an attempt lives without a heartbeat from its Responder.
const ATTEMPT_LEASE: Duration = Duration::from_secs(12);

/// A move of the clock past the dispatch grace that stays inside the lease of a node (fifteen seconds).
const PAST_THE_DISPATCH_GRACE: Duration = Duration::from_secs(11);

/// A move of the clock past the lease of an attempt that stays inside the lease of a node.
const PAST_THE_ATTEMPT_LEASE: Duration = Duration::from_secs(13);

const BACKEND_REFUSED: &str = "admissions are refused: the Backend does not confirm them";

const NOT_DELIVERED: &str = "an invocation whose streams this node cannot read was not delivered";

/// Which step of the opening of its channels the Backend fails.
#[derive(Clone, Copy)]
enum Step {
    /// The grant of `up`, the first of the opening: no channel is open.
    TheGrant,
    /// The append of the first item the header carried, after both channels were granted.
    TheFirstItem,
}

impl Step {
    fn method(self) -> &'static str {
        match self {
            Self::TheGrant => "grant",
            Self::TheFirstItem => "append",
        }
    }

    /// Why the node cannot tell a Responder of the call.
    fn reason(self, call_id: &str) -> String {
        match self {
            Self::TheGrant => {
                format!("the Up channel of the streaming call {call_id} was never granted")
            }
            Self::TheFirstItem => format!(
                "the header of the streaming call {call_id} carried a first item that its channel does not hold"
            ),
        }
    }

    /// What the Backend holds of the grant of `up` after the failed opening.
    fn granted_items(self) -> String {
        match self {
            Self::TheGrant => String::new(),
            Self::TheFirstItem => WINDOW_ITEMS.to_string(),
        }
    }
}

async fn everything_the_responder_was_sent(
    mut session: Session,
) -> Result<Vec<session_server_frame::Frame>, Box<dyn std::error::Error>> {
    session.close();
    let mut sent = Vec::new();
    while let Some(SessionServerFrame { frame: Some(frame) }) = session.next(GRACE).await? {
        sent.push(frame);
    }
    Ok(sent)
}

/// Two nodes serving the `Chat` op, a Responder on the second, and the means to fail a call of the first.
async fn cluster_of_a_caller_node_and_a_responder_node()
-> Result<(Cluster, Session, Interventions, String), Box<dyn std::error::Error>> {
    let mut options = on_a_manual_clock(2);
    options.extra.interference = true;
    options.timing.dispatch_grace = DISPATCH_GRACE;
    options.timing.lease_ttl = ATTEMPT_LEASE;
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let contract: Contract = streaming_billing()?.with_op_options("Invoices", "Chat", windowed)?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    let session = serving(&cluster.raw_client(1).await?, &contract, CHAT).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let launch = cluster
        .nodes
        .first()
        .ok_or("the caller's node is no node")?
        .launch_token()
        .to_owned();
    Ok((cluster, session, interventions, launch))
}

/// Waits until the caller's node has said, with nothing left unsaid, that it refuses admissions the Backend does
/// not confirm.
async fn until_the_caller_node_said_it_refuses(cluster: &Cluster) -> Test {
    ostrel_e2e::wait::until(
        "the caller's node saying it refuses admissions the Backend does not confirm",
        GRACE,
        || async {
            cluster
                .node(0)
                .logs
                .lines()
                .iter()
                .any(|line| {
                    serde_json::from_str::<serde_json::Value>(line).is_ok_and(|line| {
                        line.get("msg").and_then(serde_json::Value::as_str) == Some(BACKEND_REFUSED)
                            && line
                                .get("refusals_not_said")
                                .and_then(serde_json::Value::as_u64)
                                == Some(0)
                    })
                })
                .then_some(())
        },
    )
    .await?;
    Ok(())
}

async fn a_stream_whose_channels_failed_to_open_reaches_no_responder_and_ends_with_its_attempt_lease(
    step: Step,
) -> Test {
    let (cluster, session, interventions, launch) =
        cluster_of_a_caller_node_and_a_responder_node().await?;
    let failed = interventions.fail_next(&launch, step.method())?;

    let mut call = cluster
        .raw_client(0)
        .await?
        .invoke_listing(CALLER_WITH_STREAMS);
    call.send(header_frame(call_header(CHAT, item("one"))))
        .await?;
    interventions.until_acknowledged(&launch, &failed).await?;
    let told = loop {
        match call.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(invoke_server_frame::Frame::Keepalive(_)) => {}
            Some(invoke_server_frame::Frame::Final(done)) => break done,
            other => {
                return Err(format!("the caller was sent {other:?}, not the final frame").into());
            }
        }
    };
    let outcome = told.outcome.ok_or("the final frame has no outcome")?;
    let call_id: CallId = outcome.call_id.parse()?;
    let id = call_id.to_string();

    assert_eq!(
        triple(&outcome),
        (
            OutcomeCode::Internal,
            Executed::Unknown,
            "BACKEND_AMBIGUOUS"
        ),
        "the caller is told the Backend did not confirm the admission, and the id of the call it may have admitted"
    );
    until_the_caller_node_said_it_refuses(&cluster).await?;
    assert_eq!(
        cluster.redis.call_field(&id, "s:up:gseq").await?,
        step.granted_items(),
        "the channel holds the grants the opening made before the Backend failed it"
    );
    assert_eq!(
        cluster.redis.stream_entries(&id, "up").await?,
        0,
        "no first item was taken"
    );

    cluster
        .advance_clock_past_a_node_lease(PAST_THE_DISPATCH_GRACE)
        .await?;
    cluster.until_reapers_passed(ExpiryKind::Dispatch).await?;
    until_logged(
        &cluster,
        1,
        "the node saying it did not deliver the call",
        NOT_DELIVERED,
        "call_id",
        &id,
    )
    .await?;
    advance_clock_through_a_reaper_pass(
        &cluster,
        ExpiryKind::AttemptLease,
        &[0, 1],
        PAST_THE_ATTEMPT_LEASE,
    )
    .await?;
    let ended_state = cluster.redis.call_field(&id, "state").await?;
    let ended_outcome = cluster.redis.call_field(&id, "outcome").await?;
    let sent = everything_the_responder_was_sent(session).await?;

    assert_eq!(
        sent.iter()
            .filter(|frame| matches!(frame, session_server_frame::Frame::Invocation(_)))
            .count(),
        0,
        "the Responder was told of a call whose channels were not open: {sent:?}"
    );
    assert!(
        cluster
            .node(1)
            .logs
            .says(NOT_DELIVERED, "reason", &step.reason(&id)),
        "the node says why it could not tell the Responder"
    );
    assert_eq!(ended_state, "COMPLETED");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&ended_outcome)?,
        serde_json::json!({"attempts": "1", "executed": "UNKNOWN", "code": "RESPONDER_LOST"}),
        "the attempt nobody was told of ended with its lease, and the call with it"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_whose_grant_the_backend_failed_reaches_no_responder_and_ends_with_its_attempt_lease()
-> Test {
    Box::pin(
        a_stream_whose_channels_failed_to_open_reaches_no_responder_and_ends_with_its_attempt_lease(
            Step::TheGrant,
        ),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_whose_first_item_the_backend_failed_to_take_reaches_no_responder_and_ends_with_its_attempt_lease()
-> Test {
    Box::pin(
        a_stream_whose_channels_failed_to_open_reaches_no_responder_and_ends_with_its_attempt_lease(
            Step::TheFirstItem,
        ),
    )
    .await
}
