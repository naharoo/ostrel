//! The Admin API as an operator uses it: every read family through a real node on Redis.

use ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET;
use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_e2e::cluster::{Cluster, ClusterOptions, ControlAnswer};
use ostrel_e2e::config_options::{ConfigOptions, ControlPrincipal, ControlRole};
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::gateway::v1::Register;
use reqwest::Method;
use serde_json::{Value, json};

use crate::session::{Answer, billing_registration, open, register};
use crate::support::{
    BILLING_PACKAGE, LONG_CALL, Test, accepted, busy_responder_cluster, cluster_with, create_call,
    issue_call, options,
};

const ARCHIVE: &str = "acme.billing.v1.Invoices/Archive";

/// The text at `pointer` of `value`, empty where there is none.
fn text(value: &Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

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
    assert_config_is_what_the_nodes_audited(&cluster, &config, &started);
    Ok(())
}

fn assert_config_is_what_the_nodes_audited(
    cluster: &Cluster,
    config: &ControlAnswer,
    started: &ControlAnswer,
) {
    let hash = text(&config.body, "/hash");
    let hash = hash.as_str();
    assert!(hash.starts_with("sha256:"), "{hash}");
    assert_eq!(
        text(&config.body, "/config/cluster/name"),
        cluster.cluster_name(),
        "{:?}",
        config.body
    );
    let started_hashes: Vec<String> = items(&started.body)
        .iter()
        .map(|item| text(item, "/details/config_hash"))
        .collect();
    assert_eq!(started_hashes.len(), 2, "{:?}", started.body);
    assert!(
        started_hashes.iter().any(|started| started == hash),
        "the hash the node serves is the one it audited at its start: {hash} in {started_hashes:?}"
    );
}

/// The registration the Admin API lists, and the answers of removing it twice.
async fn removed_registration(
    cluster: &Cluster,
    operator: &str,
) -> Result<(String, ControlAnswer, ControlAnswer), Box<dyn std::error::Error>> {
    let registrations = cluster.admin_get(0, "/registrations").await?;
    let reg_id = items(&registrations.body)
        .first()
        .and_then(|item| item["regId"].as_str().map(str::to_owned))
        .ok_or("the Responder's registration is not listed")?;
    let removed = cluster
        .admin_request(
            0,
            Method::DELETE,
            &format!("/registrations/{reg_id}"),
            operator,
            None,
        )
        .await?;
    let removed_again = cluster
        .admin_request(
            0,
            Method::DELETE,
            &format!("/registrations/{reg_id}"),
            operator,
            None,
        )
        .await?;
    Ok((reg_id, removed, removed_again))
}

fn assert_audited(call_id: &str, audited: &ControlAnswer, refusals: &ControlAnswer) {
    let cancels: Vec<(String, String, String)> = items(&audited.body)
        .iter()
        .map(|item| {
            (
                text(item, "/actor/subject"),
                text(item, "/outcome"),
                text(item, "/target"),
            )
        })
        .collect();
    assert_eq!(
        cancels,
        vec![(
            OPERATOR.to_owned(),
            "accepted".to_owned(),
            call_id.to_owned()
        )],
        "{:?}",
        audited.body
    );
    let denied: Vec<(String, String)> = items(&refusals.body)
        .iter()
        .map(|item| (text(item, "/actor/subject"), text(item, "/outcome")))
        .collect();
    assert_eq!(
        denied,
        vec![(VIEWER.to_owned(), "denied".to_owned())],
        "{:?}",
        refusals.body
    );
}

async fn cancel(
    cluster: &Cluster,
    path: &str,
    token: &str,
    reason: &str,
) -> Result<ControlAnswer, Box<dyn std::error::Error>> {
    Ok(cluster
        .admin_request(
            0,
            Method::POST,
            path,
            token,
            Some(json!({"reason": reason})),
        )
        .await?)
}

const OPERATOR: &str = "e2e-operator";
const VIEWER: &str = "e2e-viewer";

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_lists_a_running_call_and_cancels_it_a_viewer_is_refused_and_both_are_audited_a_contract_in_use_is_not_deleted_and_a_registration_is_removed()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                control_principals: vec![
                    ControlPrincipal::new(VIEWER, ControlRole::Viewer),
                    ControlPrincipal::new(OPERATOR, ControlRole::Operator),
                ],
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("answer".to_owned()).order_id("admin-cancel");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let call_id = handle.call_id().to_string();
    let operator = cluster.issuer.token(OPERATOR)?;
    let viewer = cluster.issuer.token(VIEWER)?;
    let admin = cluster.admin_token()?;

    let listed = until("the running call is listed", GRACE, || async {
        let answer = cluster
            .admin_request(0, Method::GET, "/calls?state=RUNNING", &operator, None)
            .await
            .ok()?;
        items(&answer.body)
            .iter()
            .any(|item| item["callId"] == json!(call_id))
            .then_some(answer)
    })
    .await?;
    let cancel_path = format!("/calls/{call_id}:cancel");
    let refused = cancel(&cluster, &cancel_path, &viewer, "a viewer tries").await?;
    let kept = cluster
        .admin_request(
            0,
            Method::DELETE,
            &format!("/contracts/{}", example_contract::PACKAGE),
            &admin,
            None,
        )
        .await?;
    let cancelled = cancel(&cluster, &cancel_path, &operator, "the operator says stop").await?;
    let detail = cluster.admin_get(0, &format!("/calls/{call_id}")).await?;
    let audited = until("the cancel is audited", GRACE, || async {
        let answer = cluster
            .admin_get(0, "/audit?action=call.cancelled")
            .await
            .ok()?;
        (!items(&answer.body).is_empty()).then_some(answer)
    })
    .await?;
    let refusals = until("the refusal of the viewer is audited", GRACE, || async {
        let answer = cluster
            .admin_get(0, "/audit?action=control.denied")
            .await
            .ok()?;
        (!items(&answer.body).is_empty()).then_some(answer)
    })
    .await?;
    let (reg_id, removed, removed_again) = removed_registration(&cluster, &operator).await?;
    responder.release("answer").await?;

    assert_eq!(listed.status, 200);
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    assert_eq!(kept.status, 409, "{:?}", kept.body);
    assert_eq!(kept.body["type"], json!("urn:ostrel:control:conflict"));
    assert!(
        kept.body["ops"]
            .as_array()
            .is_some_and(|ops| !ops.is_empty()),
        "the refusal names the ops in use: {:?}",
        kept.body
    );
    assert_eq!(cancelled.status, 200, "{:?}", cancelled.body);
    assert_eq!(
        detail.body["cancel"]["reason"],
        json!("the operator says stop")
    );
    assert_eq!(
        detail.body["cancel"]["by"],
        json!(format!("control:{OPERATOR}"))
    );
    assert_audited(&call_id, &audited, &refusals);
    assert_eq!(removed.status, 200, "{:?}", removed.body);
    assert_eq!(removed.body["regId"], json!(reg_id));
    assert_eq!(removed_again.status, 404, "{:?}", removed_again.body);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_calls_listing_filters_and_its_cursor_survives_a_call_admitted_between_two_pages()
-> Test {
    let busy = busy_responder_cluster().await?;
    let mut created = Vec::new();
    for number in 0..5 {
        let order = Behaviour::Answer.order_id(&format!("paged-{number}"));
        created.push(
            accepted(&busy.caller, create_call(&order, LONG_CALL)?)
                .await?
                .call_id()
                .to_string(),
        );
    }
    for number in 0..2 {
        let order = Behaviour::Answer.order_id(&format!("other-{number}"));
        accepted(&busy.caller, issue_call(&order, LONG_CALL)?).await?;
    }
    let filter = format!("/calls?state=QUEUED&op={}", Orders::CREATE);
    let query = format!("{filter}&limit=2");
    until("the five calls are queued", GRACE, || async {
        let listed = busy
            .cluster
            .admin_get(0, &format!("{filter}&limit=100"))
            .await
            .ok()?;
        (items(&listed.body).len() == 5).then_some(())
    })
    .await?;

    let first = busy.cluster.admin_get(0, &query).await?;
    let late = accepted(
        &busy.caller,
        create_call(&Behaviour::Answer.order_id("paged-late"), LONG_CALL)?,
    )
    .await?
    .call_id()
    .to_string();
    let mut seen: Vec<String> = ids_of(&first.body);
    let mut next = first
        .body
        .get("next")
        .and_then(Value::as_str)
        .map(str::to_owned);
    while let Some(cursor) = next {
        let page = busy
            .cluster
            .admin_get(0, &format!("{query}&cursor={cursor}"))
            .await?;
        assert_eq!(page.status, 200, "{:?}", page.body);
        seen.extend(ids_of(&page.body));
        next = page
            .body
            .get("next")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }

    let mut sorted = seen.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(seen, sorted, "the pages list by call id, each call once");
    let originals: Vec<String> = seen
        .iter()
        .filter(|id| created.contains(id))
        .cloned()
        .collect();
    let mut expected = created.clone();
    expected.sort();
    assert_eq!(
        originals, expected,
        "no call the first page did not reach is skipped"
    );
    let strangers: Vec<&String> = seen.iter().filter(|id| !created.contains(id)).collect();
    assert!(
        strangers.iter().all(|id| **id == late),
        "only the call admitted between the pages may be added: {strangers:?}"
    );
    Ok(())
}

fn ids_of(body: &Value) -> Vec<String> {
    items(body)
        .iter()
        .map(|item| text(item, "/callId"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_clients_listing_shows_the_names_of_their_methods_and_no_secret_or_hash() -> Test {
    let registry = ConfigOptions::default();
    let client = registry
        .clients
        .first()
        .ok_or("the default options have no client")?
        .clone();
    let secret = client.secret.clone().ok_or("the client has no secret")?;
    let hash = client.secret_hash.clone().ok_or("the client has no hash")?;
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: registry,
            ..Extra::default()
        },
        ..options(1)
    })
    .await?;

    let listed = cluster.admin_get(0, "/clients").await?;

    assert_eq!(listed.status, 200, "{:?}", listed.body);
    let shown = listed.body.to_string();
    assert!(!shown.contains(&secret), "the secret is shown: {shown}");
    assert!(!shown.contains(&hash), "the hash is shown: {shown}");
    let ours: Vec<Value> = items(&listed.body)
        .into_iter()
        .filter(|item| item["clientId"] == json!(client.id))
        .collect();
    assert_eq!(ours.len(), 1, "{shown}");
    let mut keys: Vec<&String> = ours[0]
        .as_object()
        .ok_or("an item is no object")?
        .keys()
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec!["clientId", "enabled", "labels", "methods"],
        "{shown}"
    );
    assert_eq!(ours[0]["methods"], json!(["client_secret"]), "{shown}");
    Ok(())
}
