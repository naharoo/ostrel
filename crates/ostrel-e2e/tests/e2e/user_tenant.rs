//! Acceptance clause 4 of milestone M4: a tenant resolved from a user attribute reaches the call record, the
//! Responder and the logs, and the order of resolution is pinned: the user's attribute decides before the
//! client's label does.

use ostrel_contract_fixtures::passport_contract::Passports;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Invocation, OutcomeCode as WireCode, session_server_frame,
};
use serde_json::Value;

use crate::admission::header_frame;
use crate::session::{Answer, Session, grant_credits, next_frame, open, register};
use crate::support::{Test, accepted_call_id, final_of};
use crate::user_support::{
    Users, cluster_of_users, header_for, pass_result, passports_registration, user_token,
    user_token_in,
};

const CLIENT_TENANT: &str = "client-tenant";
const USER_TENANT: &str = "user-tenant";

/// The nodes' logs, as the lines that parse.
fn logged(cluster: &Cluster) -> Vec<Value> {
    cluster
        .nodes
        .iter()
        .flat_map(|node| node.logs.lines())
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect()
}

/// What a call of one user shows of its tenant in the call record and in the `Invocation` its Responder got.
struct Seen {
    call_id: String,
    record: String,
    responder: String,
}

/// The tenant of every log line that names `call_id`, `None` for one that carries none. It reads them once the
/// call's `a call watch is open` line is there, which the node writes for every call it serves, and a later
/// line of the call is read only if it was written by then: a call has no line that says its logging is over,
/// so callers read after the call, and after whatever else the node has served since.
async fn tenants_logged(
    cluster: &Cluster,
    call_id: &str,
) -> Result<Vec<Option<String>>, Box<dyn std::error::Error>> {
    let lines_of_the_call = || -> Vec<Value> {
        logged(cluster)
            .into_iter()
            .filter(|line| line["call_id"] == call_id)
            .collect()
    };
    until("the line that says a call watch is open", GRACE, || {
        let open = lines_of_the_call()
            .iter()
            .any(|line| line["msg"] == "a call watch is open");
        std::future::ready(open.then_some(()))
    })
    .await?;
    Ok(lines_of_the_call()
        .iter()
        .map(|line| line["tenant"].as_str().map(str::to_owned))
        .collect())
}

/// Makes a call of `Passports::GREET` for the user holding `token`, serves it from `session`, and reads the
/// tenant of the call from the call record and from the invocation.
async fn tenant_seen_by(
    cluster: &Cluster,
    session: &mut Session,
    token: &str,
) -> Result<Seen, Box<dyn std::error::Error>> {
    let caller = cluster.raw_client(0).await?;
    let mut call = caller.invoke();
    call.send(header_frame(header_for(Passports::GREET, "v-1", token)))
        .await?;
    let id = accepted_call_id(&mut call).await?;
    let invocation = loop {
        if let session_server_frame::Frame::Invocation(invocation) = next_frame(session).await? {
            break invocation;
        }
    };
    let Invocation { tenant, r#ref, .. } = invocation;
    session
        .send(pass_result(r#ref.as_ref().ok_or("no attempt")?, "v-1"))
        .await?;
    let done = final_of(&mut call).await?;
    assert_eq!(done.outcome.ok_or("no outcome")?.code(), WireCode::Ok);
    let call_id = id.to_string();
    let record = cluster.redis.call_field(&call_id, "tenant").await?;
    Ok(Seen {
        call_id,
        record,
        responder: tenant,
    })
}

/// A cluster whose one client carries the label `tenant: client-tenant`, whose user tokens may name a tenant,
/// and whose nodes log at debug, with a Responder session that has credits for two calls.
async fn cluster_of_a_labelled_client(
    idp: &Issuer,
) -> Result<(Cluster, Session), Box<dyn std::error::Error>> {
    let mut client = ConfigOptions::default().clients.remove(0);
    client.labels = vec![("tenant".to_owned(), CLIENT_TENANT.to_owned())];
    let cluster = cluster_of_users(Users {
        require_client_auth: true,
        extra: Extra {
            options: ConfigOptions {
                clients: vec![client],
                ..ConfigOptions::default()
            },
            log_level: Some("debug".to_owned()),
            ..Extra::default()
        },
        ..Users::of(idp)
    })
    .await?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, passports_registration("pass", "pass", 2)).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 2).await?;
    Ok((cluster, session))
}

/// Clause 4. A user whose token names a tenant is in that tenant, though the client it calls as is labelled
/// with another; a user whose token names none is in the tenant of the client's label. Each is read from the
/// call record, from the `Invocation` the Responder gets and from the log lines of the call.
///
/// The mutation that fails it: the default tenant expression reads the client's label before the user's
/// attribute, so the first user's call is in `client-tenant` in all three places.
#[tokio::test(flavor = "multi_thread")]
async fn a_tenant_resolved_from_a_user_attribute_reaches_the_call_record_the_responder_and_the_logs()
-> Test {
    let idp = Issuer::start().await?;
    let (cluster, mut session) = Box::pin(cluster_of_a_labelled_client(&idp)).await?;

    let with_a_tenant = tenant_seen_by(
        &cluster,
        &mut session,
        &user_token_in(&idp, "carol", USER_TENANT)?,
    )
    .await?;
    let without = tenant_seen_by(&cluster, &mut session, &user_token(&idp, "dave")?).await?;

    assert_eq!(with_a_tenant.record, USER_TENANT, "the call record");
    assert_eq!(with_a_tenant.responder, USER_TENANT, "the Responder");
    assert_eq!(without.record, CLIENT_TENANT, "the call record");
    assert_eq!(without.responder, CLIENT_TENANT, "the Responder");
    for (seen, tenant) in [(&with_a_tenant, USER_TENANT), (&without, CLIENT_TENANT)] {
        let tenants = tenants_logged(&cluster, &seen.call_id).await?;
        assert!(!tenants.is_empty(), "no line of the call was logged");
        assert!(
            tenants
                .iter()
                .all(|logged| logged.as_deref() == Some(tenant)),
            "the logs of a call of {tenant}: {tenants:?}"
        );
    }
    Ok(())
}
