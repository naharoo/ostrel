//! What is left of a finished call once the time it is retained for has passed.

use std::time::Duration;

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::raw_client::RawError;
use ostrel_e2e::wait::until;
use ostrel_e2e::warehouse::invoice_number;
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, GetCallRequest, OutcomeCode as WireCode,
    RejectReason as WireReason,
};
use ostrel_testkit::billing_contract::pb as billing;
use prost::Message as _;
use tonic::Code;

use crate::support::{
    LONG_CALL, Test, accepted, attach_header_frame, cluster_with, final_of, issue_call, options,
    outcome_of, recorded, triple,
};

/// How long a finished call stays readable when its op sets no retention of its own.
const RETENTION: Duration = Duration::from_mins(15);

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_call_is_read_and_attached_to_until_its_retention_has_passed_and_is_unknown_to_both_after()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: Duration::from_hours(3),
            ..Timing::default()
        },
        ..options(2)
    })
    .await?;
    let _responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let handle = accepted(&caller, issue_call("o-retained", LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.result().await;
    let raw = cluster.raw_client(1).await?;

    cluster.advance_clock(RETENTION - Duration::from_mins(1))?;
    let retained = recorded(&cluster, 1, call_id).await?;
    let mut attaching = raw.attach();
    attaching.send(attach_header_frame(call_id)).await?;
    let attached = final_of(&mut attaching).await?;
    cluster.advance_clock(Duration::from_mins(2))?;
    let swept = until("the record swept", Duration::from_secs(20), || async {
        let read = raw
            .get_call(GetCallRequest {
                call_id: call_id.to_string(),
                ..GetCallRequest::default()
            })
            .await;
        match read {
            Err(RawError::Status(status)) => Some(status),
            Err(_) | Ok(_) => None,
        }
    })
    .await?;
    let mut attaching_again = raw.attach();
    attaching_again.send(attach_header_frame(call_id)).await?;
    let unknown = final_of(&mut attaching_again).await?;

    assert_eq!(retained.state(), WireState::Completed);
    assert_eq!(
        triple(outcome_of(&retained)?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    assert_eq!(
        billing::Invoice::decode(retained.payload.as_slice())?.number,
        invoice_number("o-retained"),
        "the result is still there"
    );
    assert_eq!(
        attached.outcome.as_ref().map(|outcome| triple(outcome)),
        Some((WireCode::Ok, WireExecuted::Yes, ""))
    );
    assert_eq!(
        (swept.code(), swept.message()),
        (Code::NotFound, "unknown call")
    );
    let unknown = unknown
        .outcome
        .ok_or("the attach ended without an outcome")?;
    assert_eq!(
        (unknown.code(), unknown.reject_reason()),
        (WireCode::Rejected, WireReason::NotFound)
    );
    Ok(())
}
