//! A call that outlived the revision it ran under, through a running cluster: the revision is swept by a node
//! whose caps bound it earlier than the caps of the node that admitted the call, and the call is still there.
//!
//! The sweep deletes a revision beyond `registry.retained_revisions` once `caps.max_timeout`, the larger of
//! `caps.max_result_retention` and `caps.max_dedup_window`, and a day have passed since a newer revision
//! replaced it, each read from the caps of the node that sweeps. The node that admits the call keeps its
//! finished calls for ten days, so a node on the default caps sweeps the revision while the call is kept.
//!
//! Two nodes of the smaller caps run beside the admitting node. A node keeps the older revision it has read for a
//! call, so the first of them reads the call before the sweep, which shows that a node of those caps can tell it
//! in the revision it ran under, and the second reads it only after the sweep, from the Backend.
//!
//! The clock moves in two steps around the bound of the sweeping node: an hour short of it every node has swept
//! and the revision is still held, and an hour past it the revision is gone. Both moves together stay short of
//! the bound of the admitting node.

use std::time::Duration;

use ostrel_backend::types::SweepKind;
use ostrel_contract_fixtures::forms_contract::{self, Bookings};
use ostrel_e2e::cluster::{Cluster, ClusterOptions, Deployment};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use serde_json::{Value, json};

use crate::http_support::{
    HoldingResponder, HttpAnswer, JSON, Request, SERVED_OPS, Web, at, booking_json, client_token,
    cluster_of_forms_on, web_url_of,
};
use crate::m6_acceptance::read_call;
use crate::support::{TOKENS_OUT_OF_REACH_OF_THE_CLOCK, Test, options};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::CallState as WireState;

const RETENTION_OF_THE_ADMITTING_NODE: Duration = Duration::from_hours(240);
const MAX_TIMEOUT: Duration = Duration::from_hours(4);
/// The default dedup window, which is larger than the default result retention of a day.
const LONGER_OF_THE_DEFAULT_WINDOWS: Duration = Duration::from_hours(24 * 7);
const A_DAY: Duration = Duration::from_hours(24);
const AN_HOUR: Duration = Duration::from_hours(1);
const SWEEPING_NODES_BOUND: Duration = MAX_TIMEOUT
    .saturating_add(LONGER_OF_THE_DEFAULT_WINDOWS)
    .saturating_add(A_DAY);
const ADMITTING_NODES_BOUND: Duration = MAX_TIMEOUT
    .saturating_add(RETENTION_OF_THE_ADMITTING_NODE)
    .saturating_add(A_DAY);
const SHORT_OF_THE_SWEEPING_NODES_BOUND: Duration = SWEEPING_NODES_BOUND.saturating_sub(AN_HOUR);
const PAST_THE_SWEEPING_NODES_BOUND: Duration = AN_HOUR.saturating_mul(2);
const _: () = assert!(
    SHORT_OF_THE_SWEEPING_NODES_BOUND.as_secs() + PAST_THE_SWEEPING_NODES_BOUND.as_secs()
        < ADMITTING_NODES_BOUND.as_secs()
);
const ADMIN_TOKEN_LIFETIME: Duration = Duration::from_hours(24 * 30);
pub(crate) const REVISIONS_PATH: &str = "/contracts/acme.forms.v1/revisions";

fn admitting_options(retention: Option<Duration>) -> ConfigOptions {
    ConfigOptions {
        manual_clock: true,
        token_ttl: Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
        result_retention: retention,
        ..ConfigOptions::default()
    }
}

pub(crate) async fn revisions_held(
    cluster: &Deployment,
    admin: &str,
) -> Result<Value, Box<dyn std::error::Error>> {
    let read = cluster
        .admin_request(0, reqwest::Method::GET, REVISIONS_PATH, admin, None)
        .await?;
    assert_eq!(read.status, 200, "{:?}", read.body);
    Ok(read.body)
}

pub(crate) fn held_revisions(listed: &Value) -> Vec<u64> {
    let mut numbers: Vec<u64> = at(listed, "/items")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|revision| at(revision, "/revision").as_u64())
        .collect();
    numbers.sort_unstable();
    numbers
}

async fn call_resource(
    url: &str,
    token: &str,
    call_id: CallId,
) -> Result<HttpAnswer, Box<dyn std::error::Error>> {
    Request::get(&format!("{url}/v1/calls/{call_id}"))
        .bearer(token)
        .send()
        .await
}

/// A cluster whose one node keeps its finished calls for ten days, and a call that ran under the first revision of
/// the forms contract and finished.
struct FinishedInTheFirstRevision {
    cluster: Cluster,
    _responder: HoldingResponder,
    admin: String,
    token: String,
    call_id: CallId,
    finished: HttpAnswer,
}

async fn finished_in_the_first_revision()
-> Result<FinishedInTheFirstRevision, Box<dyn std::error::Error>> {
    let cluster = cluster_of_forms_on(
        &Web::of_clients(),
        ClusterOptions {
            extra: Extra {
                options: admitting_options(Some(RETENTION_OF_THE_ADMITTING_NODE)),
                sections: vec!["registry:\n  retained_revisions: 1".to_owned()],
                ..Extra::default()
            },
            timing: Timing {
                lease_ttl: Duration::from_hours(720),
                ..Timing::default()
            },
            ..options(1)
        },
    )
    .await?;
    let admin = cluster.admin_token_valid_for(ADMIN_TOKEN_LIFETIME)?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 1).await?;
    let admitting_url = web_url_of(&cluster, 0)?;
    let token = client_token(&cluster).await?;
    let accepted = bounded("the call accepted", GRACE, async {
        Request::post(&format!("{admitting_url}/v1/ops/{}", Bookings::HOLD))
            .bearer(&token)
            .header("prefer", "respond-async")
            .body(JSON, booking_json("b-swept").into_bytes())
            .send()
            .await
    })
    .await??;
    let call_id: CallId = accepted.call_id()?.parse()?;
    let invocation = responder.invocation().await?;
    responder
        .confirm(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "b-swept",
            "told in the first revision",
        )
        .await?;
    let finished = until("the call finished", GRACE, || async {
        let read = call_resource(&admitting_url, &token, call_id).await.ok()?;
        (at(&read.json().ok()?, "/state") == "COMPLETED").then_some(read)
    })
    .await?;
    Ok(FinishedInTheFirstRevision {
        cluster,
        _responder: responder,
        admin,
        token,
        call_id,
        finished,
    })
}

/// The mutation that fails it: the node tells a call whose revision it cannot read in the latest revision,
/// which has no `note`, so the resource answers `200` with a result and the `INTERNAL` problem is never told.
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_call_whose_revision_a_node_of_smaller_caps_swept_is_kept_and_cannot_be_told_as_json()
-> Test {
    let FinishedInTheFirstRevision {
        mut cluster,
        _responder,
        admin,
        token,
        call_id,
        finished,
    } = Box::pin(finished_in_the_first_revision()).await?;
    let pushed = cluster
        .push_everywhere(
            0,
            forms_contract::PACKAGE,
            forms_contract::NEXT_DESCRIPTOR_SET,
        )
        .await?;
    let sweeping = cluster
        .spawn_node_with_options(admitting_options(None))
        .await?;
    let sweeping_url = web_url_of(&cluster, sweeping)?;
    let telling = cluster
        .spawn_node_with_options(admitting_options(None))
        .await?;
    let telling_url = web_url_of(&cluster, telling)?;
    let held_before = held_revisions(&revisions_held(&cluster, &admin).await?);
    let told_before = call_resource(&sweeping_url, &token, call_id).await?;

    cluster
        .advance_clock(SHORT_OF_THE_SWEEPING_NODES_BOUND)
        .await?;
    cluster.until_sweeps_passed(SweepKind::Revisions).await?;
    let held_short_of_the_bound = held_revisions(&revisions_held(&cluster, &admin).await?);
    cluster.advance_clock(PAST_THE_SWEEPING_NODES_BOUND).await?;
    cluster.until_sweeps_passed(SweepKind::Revisions).await?;
    let token = client_token(&cluster).await?;
    let held_after = held_revisions(&revisions_held(&cluster, &admin).await?);
    let told = call_resource(&telling_url, &token, call_id).await?;
    let kept = read_call(&cluster, sweeping, call_id)
        .await?
        .map_err(|status| format!("the call was not kept: {status:?}"))?;

    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    assert_eq!(finished.status, 200, "{finished:?}");
    assert_eq!(
        at(&finished.json()?, "/result"),
        &json!({"bookingId": "b-swept", "note": "told in the first revision"}),
        "before the sweep the call is told in the revision it ran under"
    );
    assert_eq!(held_before, vec![1, 2]);
    assert_eq!(told_before.status, 200, "{told_before:?}");
    assert_eq!(
        at(&told_before.json()?, "/result"),
        &json!({"bookingId": "b-swept", "note": "told in the first revision"}),
        "before the sweep the node of smaller caps tells the call in the revision it ran under, read from the Backend"
    );
    assert_eq!(
        held_short_of_the_bound,
        vec![1, 2],
        "an hour short of the bound of the sweeping node no node has swept the first revision"
    );
    assert_eq!(
        held_after,
        vec![2],
        "the sweeping node deleted the first revision"
    );
    assert_eq!(
        kept.state(),
        WireState::Completed,
        "the call outlived its revision"
    );
    assert_eq!(told.status, 500, "{told:?}");
    let problem = told.json()?;
    assert_eq!(at(&problem, "/outcome/code").as_str(), Some("INTERNAL"));
    assert_eq!(
        at(&problem, "/detail").as_str(),
        Some("the result of the call cannot be told")
    );
    Ok(())
}
