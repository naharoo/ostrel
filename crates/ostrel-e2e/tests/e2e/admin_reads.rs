//! The Admin API as an operator uses it: every read family through a real node on Redis.

use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_proto::ostrel::gateway::v1::Register;
use ostrel_testkit::billing_contract::DESCRIPTOR_SET;
use serde_json::{Value, json};

use crate::session::{Answer, billing_registration, open, register};
use crate::support::{BILLING_PACKAGE, Test, cluster_with, options};

const ARCHIVE: &str = "acme.billing.v1.Invoices/Archive";

fn items(body: &Value) -> Vec<Value> {
    body.get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_reads_contracts_revisions_the_diff_ops_registrations_nodes_the_config_and_the_audit_of_a_cluster()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let original = Contract::of(DESCRIPTOR_SET)?;
    let additive = original.clone().with_rpc("Invoices", "Archive")?;
    cluster
        .push_everywhere(0, BILLING_PACKAGE, &additive.descriptor_set)
        .await?;
    let mut session = open(&cluster.raw_client(1).await?).await?;
    let Answer::Registered(registered) = register(
        &mut session,
        Register {
            ops: vec![ARCHIVE.to_owned()],
            descriptor_set: additive.descriptor_set.clone(),
            descriptor_hash: additive.content_hash.clone(),
            ..billing_registration("archive", "raw")
        },
    )
    .await?
    else {
        return Err("the registration was refused".into());
    };

    let contracts = cluster.admin_get(0, "/contracts").await?;
    let revisions = cluster
        .admin_get(0, &format!("/contracts/{BILLING_PACKAGE}/revisions"))
        .await?;
    let forward = cluster
        .admin_get(
            0,
            &format!("/contracts/{BILLING_PACKAGE}/revisions/2/diff?against=1"),
        )
        .await?;
    let backward = cluster
        .admin_get(
            0,
            &format!("/contracts/{BILLING_PACKAGE}/revisions/1/diff?against=2"),
        )
        .await?;
    let registrations = until("the registration is listed", GRACE, || async {
        let listed = cluster.admin_get(0, "/registrations").await.ok()?;
        (!items(&listed.body).is_empty()).then_some(listed)
    })
    .await?;
    let ops = cluster.admin_get(0, "/ops").await?;
    let nodes = cluster.admin_get(0, "/nodes").await?;
    let config = cluster.admin_get(0, "/config").await?;
    let started = cluster.admin_get(0, "/audit?action=node.started").await?;

    let held: Vec<(String, u64)> = items(&contracts.body)
        .iter()
        .filter(|item| item["package"] == BILLING_PACKAGE)
        .map(|item| {
            (
                BILLING_PACKAGE.to_owned(),
                item["revision"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    assert_eq!(held, vec![(BILLING_PACKAGE.to_owned(), 2)]);
    let numbers: Vec<u64> = items(&revisions.body)
        .iter()
        .map(|item| item["revision"].as_u64().unwrap_or(0))
        .collect();
    assert_eq!(numbers, vec![1, 2]);
    assert_eq!(
        (
            forward.status,
            forward.body["compatible"].clone(),
            forward.body["breaking"].clone()
        ),
        (200, json!(true), json!([]))
    );
    assert_eq!(
        (backward.status, backward.body["compatible"].clone()),
        (200, json!(false))
    );
    assert_eq!(
        backward.body["breaking"],
        json!([{
            "rule": "RPC_DELETED",
            "path": ARCHIVE,
            "detail": "the op was removed while it has live registrations or non-terminal calls"
        }])
    );
    let listed_regs = items(&registrations.body);
    assert_eq!(listed_regs.len(), 1, "{:?}", registrations.body);
    assert_eq!(listed_regs[0]["regId"], json!(registered.reg_id));
    assert_eq!(listed_regs[0]["ops"], json!([ARCHIVE]));
    let archive: Vec<Value> = items(&ops.body)
        .into_iter()
        .filter(|op| op["op"] == ARCHIVE)
        .collect();
    assert_eq!(archive.len(), 1, "{:?}", ops.body);
    assert_eq!(archive[0]["liveRegistrations"], json!(1));
    assert_eq!(items(&nodes.body).len(), 2, "{:?}", nodes.body);
    let hash = config.body["hash"]
        .as_str()
        .ok_or("the config has no hash")?;
    assert!(hash.starts_with("sha256:"), "{hash}");
    assert_eq!(
        config.body["config"]["cluster"]["name"],
        json!(cluster.cluster_name()),
        "{:?}",
        config.body
    );
    let started_hashes: Vec<String> = items(&started.body)
        .iter()
        .map(|item| {
            item["details"]["config_hash"]
                .as_str()
                .unwrap_or("")
                .to_owned()
        })
        .collect();
    assert_eq!(started_hashes.len(), 2, "{:?}", started.body);
    assert!(
        started_hashes.iter().any(|started| started == hash),
        "the hash the node serves is the one it audited at its start: {hash} in {started_hashes:?}"
    );
    Ok(())
}
