//! The writes of the Admin API held open at the Backend, with the event that races them delivered meanwhile: a
//! bulk cancel whose client leaves while it runs, and the deletion of a contract that a push of the same package
//! gets in front of.

use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_contract_fixtures::{forms_contract, shipping_contract};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::metrics;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::OutcomeCode;
use reqwest::Method;
use serde_json::json;

use crate::admin_writes::{calls_listed, items, text};
use crate::http_support::{Web, cluster_of_forms_on};
use crate::support::{
    LONG_CALL, Test, accepted, busy_responder_cluster_on, create_call, failed, on_a_manual_clock,
    with_tokens_out_of_reach_of_the_clock,
};

const NODE: usize = 0;
const QUEUED_CREATES: usize = 4;

/// Nodes on a manual clock nobody moves, whose probe is what a release of a pause reaches them through.
fn with_interference(nodes: usize) -> ostrel_e2e::cluster::ClusterOptions {
    let mut base = with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(nodes));
    base.extra.interference = true;
    base
}

/// How many connections the control listener of `node` holds open.
async fn control_connections(
    cluster: &Cluster,
    node: usize,
) -> Result<f64, Box<dyn std::error::Error>> {
    let scraped = cluster.node(node).metrics().await?;
    Ok(metrics::sum(
        &metrics::parse(&scraped),
        "ostrel_connections",
        &[("listener", "control")],
    ))
}

/// The mutation that fails it: the route runs the bulk in the task of its request, so that the client leaving
/// ends the bulk at the call it was on, with three calls still queued and a record that says it did not finish.
#[tokio::test(flavor = "multi_thread")]
async fn a_bulk_cancel_whose_client_leaves_while_it_runs_goes_on_cancels_every_call_and_is_recorded_with_its_whole_count()
-> Test {
    let busy = busy_responder_cluster_on(with_interference(3)).await?;
    let mut handles = Vec::new();
    for number in 0..QUEUED_CREATES {
        let order = Behaviour::Answer.order_id(&format!("cut-{number}"));
        handles.push(accepted(&busy.caller, create_call(&order, LONG_CALL)?).await?);
    }
    let queued = || async {
        calls_listed(
            &busy.cluster,
            &format!("state=QUEUED&op={}", Orders::CREATE),
        )
        .await
    };
    until("every call is queued", GRACE, || async {
        (queued().await.ok()? == QUEUED_CREATES).then_some(())
    })
    .await?;
    let interventions = Interventions::in_dir(busy.cluster.dir().to_path_buf());
    let launch = busy.cluster.node(NODE).launch_token().to_owned();
    let at_the_first_call = interventions.pause_next(&launch, "cancel")?;
    let at_the_second_call = interventions.pause_next(&launch, "cancel")?;
    let token = busy.cluster.admin_token()?;
    let url = format!(
        "{}/api/v1/calls:cancel",
        busy.cluster.node(NODE).control_url()
    );
    let leaving = reqwest::Client::new();
    let bulk = tokio::spawn(async move {
        leaving
            .post(url)
            .bearer_auth(token)
            .json(&json!({"op": Orders::CREATE, "state": "QUEUED", "reason": "a bulk"}))
            .send()
            .await
    });

    interventions
        .until_acknowledged(&launch, &at_the_first_call)
        .await?;
    interventions.release_pause(&launch, &at_the_first_call)?;
    interventions
        .until_acknowledged(&launch, &at_the_second_call)
        .await?;
    let while_it_runs = control_connections(&busy.cluster, NODE).await?;
    bulk.abort();
    until("the node counting its client gone", GRACE, || async {
        (control_connections(&busy.cluster, NODE).await.ok()? < while_it_runs).then_some(())
    })
    .await?;
    let left_after_the_client_went = queued().await?;
    interventions.release_pause(&launch, &at_the_second_call)?;
    let recorded = until("the record of the bulk", GRACE, || async {
        let answer = busy
            .cluster
            .admin_get(NODE, "/audit?action=call.bulk_cancelled")
            .await
            .ok()?;
        (!items(&answer.body).is_empty()).then_some(answer)
    })
    .await?;
    let left_at_the_end = queued().await?;
    let mut outcomes = Vec::new();
    for handle in handles {
        let completion = bounded("a cancelled call's answer", GRACE, handle.result()).await?;
        outcomes.push(failed(completion)?.code());
    }

    assert_eq!(
        left_after_the_client_went,
        QUEUED_CREATES - 1,
        "the bulk had cancelled one call and was held at the second when its client left"
    );
    assert_eq!(left_at_the_end, 0);
    assert_eq!(outcomes, vec![OutcomeCode::Cancelled; QUEUED_CREATES]);
    let records = items(&recorded.body);
    assert_eq!(records.len(), 1, "{:?}", recorded.body);
    assert_eq!(
        (
            text(&records[0], "/outcome"),
            text(&records[0], "/details/count"),
            text(&records[0], "/details/reason"),
        ),
        (
            "accepted".to_owned(),
            QUEUED_CREATES.to_string(),
            "a bulk".to_owned()
        ),
        "{:?}",
        recorded.body
    );
    Ok(())
}

const FORMS: &str = forms_contract::PACKAGE;

/// A cluster of two nodes, the first interfered with, holding revision 1 of the forms contract on both.
async fn cluster_holding_forms() -> Result<Cluster, Box<dyn std::error::Error>> {
    cluster_of_forms_on(&Web::of_clients(), with_interference(2)).await
}

async fn forms_listed(cluster: &Cluster, node: usize) -> Result<bool, Box<dyn std::error::Error>> {
    let listed = cluster.admin_get(node, "/contracts").await?;
    Ok(items(&listed.body)
        .iter()
        .any(|item| item["package"] == FORMS))
}

/// The mutation that fails it: the deletion gives up at the first change of the contracts instead of reading
/// them again once, so the push that got in front of it is answered 409 and the contract stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_a_push_of_the_same_package_gets_in_front_of_reads_the_contracts_again_and_deletes_what_is_there()
-> Test {
    let cluster = cluster_holding_forms().await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let launch = cluster.node(NODE).launch_token().to_owned();
    let at_the_write = interventions.pause_next(&launch, "delete_contract")?;
    let admin = cluster.admin_token()?;
    let path = format!("/contracts/{FORMS}");

    let deleting = cluster.admin_request(NODE, Method::DELETE, &path, &admin, None);
    let pushing_first = async {
        interventions
            .until_acknowledged(&launch, &at_the_write)
            .await?;
        let pushed = cluster
            .push(1, FORMS, forms_contract::NEXT_DESCRIPTOR_SET)
            .await?;
        interventions.release_pause(&launch, &at_the_write)?;
        Ok::<_, Box<dyn std::error::Error>>(pushed)
    };
    let (deleted, pushed) = Box::pin(bounded("the deletion and the push", GRACE * 3, async {
        tokio::try_join!(async { deleting.await.map_err(Into::into) }, pushing_first)
    }))
    .await??;
    until("both nodes without the contract", GRACE, || async {
        let held = [
            forms_listed(&cluster, NODE).await.ok()?,
            forms_listed(&cluster, 1).await.ok()?,
        ];
        (held == [false, false]).then_some(())
    })
    .await?;

    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    assert_eq!(deleted.status, 200, "{:?}", deleted.body);
    assert_eq!(
        (
            deleted.body["package"].clone(),
            deleted.body["revision"].clone()
        ),
        (json!(FORMS), json!(2)),
        "the deletion read the contracts again and deleted the revision the push wrote"
    );
    Ok(())
}

/// The mutation that fails it: the deletion reads the contracts again as often as they change, so the second
/// change is followed too and the contract is deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_the_contracts_change_in_front_of_twice_is_refused_as_changed_deletes_nothing_and_is_audited_denied()
-> Test {
    let cluster = cluster_holding_forms().await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let launch = cluster.node(NODE).launch_token().to_owned();
    let first_write = interventions.pause_next(&launch, "delete_contract")?;
    let second_write = interventions.pause_next(&launch, "delete_contract")?;
    let admin = cluster.admin_token()?;
    let path = format!("/contracts/{FORMS}");

    let deleting = cluster.admin_request(NODE, Method::DELETE, &path, &admin, None);
    let changing = async {
        interventions
            .until_acknowledged(&launch, &first_write)
            .await?;
        let next_revision = cluster
            .push(1, FORMS, forms_contract::NEXT_DESCRIPTOR_SET)
            .await?;
        interventions.release_pause(&launch, &first_write)?;
        interventions
            .until_acknowledged(&launch, &second_write)
            .await?;
        let other_package = cluster
            .push(
                1,
                shipping_contract::PACKAGE,
                shipping_contract::DESCRIPTOR_SET,
            )
            .await?;
        interventions.release_pause(&launch, &second_write)?;
        Ok::<_, Box<dyn std::error::Error>>((next_revision, other_package))
    };
    let (refused, (next_revision, other_package)) =
        Box::pin(bounded("the deletion and the pushes", GRACE * 3, async {
            tokio::try_join!(async { deleting.await.map_err(Into::into) }, changing)
        }))
        .await??;
    let still_held = [
        forms_listed(&cluster, NODE).await?,
        forms_listed(&cluster, 1).await?,
    ];
    let audited = until("the refusal is audited", GRACE, || async {
        let answer = cluster
            .admin_get(NODE, "/audit?action=contract.deleted")
            .await
            .ok()?;
        (!items(&answer.body).is_empty()).then_some(answer)
    })
    .await?;
    let retried = cluster
        .admin_request(NODE, Method::DELETE, &path, &admin, None)
        .await?;

    assert_eq!(
        (next_revision.status, other_package.status),
        (200, 200),
        "{next_revision:?} {other_package:?}"
    );
    assert_eq!(refused.status, 409, "{:?}", refused.body);
    assert_eq!(
        text(&refused.body, "/detail"),
        "another push or deletion changed the contracts twice while this one ran; try again"
    );
    assert_eq!(still_held, [true, true], "nothing was deleted");
    let recorded: Vec<(String, String)> = items(&audited.body)
        .iter()
        .map(|item| (text(item, "/outcome"), text(item, "/target")))
        .collect();
    assert_eq!(recorded, vec![("denied".to_owned(), FORMS.to_owned())]);
    assert_eq!(
        (retried.status, retried.body["revision"].clone()),
        (200, json!(2)),
        "{:?}: the same deletion, with nothing in front of it, is made",
        retried.body
    );
    Ok(())
}
