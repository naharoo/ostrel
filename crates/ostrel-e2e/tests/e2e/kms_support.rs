//! A cluster whose nodes seal payloads under the `aws-kms` provider against a fake key service, serving the
//! Passports contract to users of two tenants.

use std::error::Error;
use std::time::Duration;

use ostrel_contract_fixtures::passport_contract::{self, Passports};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::raw_client::{RawClient, RawStream};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, Final, InvokeClientFrame, InvokeServerFrame,
};
use ostrel_testkit::fake_kms::FakeKms;

use crate::admission::header_frame;
use crate::support::final_of;
use crate::support::{
    LONGEST_CALL, accepted_call_id, cluster_with, on_a_manual_clock,
    with_tokens_out_of_reach_of_the_clock,
};
use crate::user_support::{header_for, user_auth_lines, user_token_in};

pub(crate) const ACME: &str = "acme";
pub(crate) const GLOBEX: &str = "globex";
pub(crate) const DEK_CACHE_TTL: Duration = Duration::from_mins(5);
pub(crate) const DEK_MAX_AGE: Duration = Duration::from_mins(10);

/// The master keys of the fake key service: one default and one for each tenant.
pub(crate) const KEYS: [&str; 3] = ["key-default", "key-acme", "key-globex"];

fn crypto_section() -> String {
    format!(
        "crypto:\n  payload_encryption:\n    provider: aws-kms\n    aws_kms:\n      key_id: key-default\n      region: eu-west-1\n      dek_scope: tenant_op\n      tenant_keys:\n        {ACME}: key-acme\n        {GLOBEX}: key-globex\n    dek_rotation:\n      max_age: {}s\n    dek_cache:\n      ttl: {}s\n",
        DEK_MAX_AGE.as_secs(),
        DEK_CACHE_TTL.as_secs(),
    )
}

pub(crate) type Invoke = RawStream<InvokeClientFrame, InvokeServerFrame>;

/// `nodes` nodes on a manual clock that encrypt every op's payloads with data keys wrapped by the fake key
/// service, which every node reaches as a caller of its own, serving Passports for the users of `idp`.
pub(crate) async fn cluster_sealing_with_kms(
    nodes: usize,
    idp: &Issuer,
    kms: &FakeKms,
) -> Result<Cluster, Box<dyn Error>> {
    cluster_with_crypto(nodes, idp, kms, crypto_section()).await
}

/// The crypto section of a cluster whose data keys are wrapped by one master key for every tenant and kept in a
/// node's cache for `cache_ttl`, with no tenant key to check again.
pub(crate) fn shared_key_crypto_section(cache_ttl: Duration) -> String {
    format!(
        "crypto:\n  payload_encryption:\n    provider: aws-kms\n    aws_kms:\n      key_id: key-default\n      region: eu-west-1\n      dek_scope: tenant_op\n    dek_rotation:\n      max_age: {}s\n    dek_cache:\n      ttl: {}s\n",
        DEK_MAX_AGE.as_secs(),
        cache_ttl.as_secs(),
    )
}

/// As [`cluster_sealing_with_kms`], with the `crypto` section `section`.
pub(crate) async fn cluster_with_crypto(
    nodes: usize,
    idp: &Issuer,
    kms: &FakeKms,
    section: String,
) -> Result<Cluster, Box<dyn Error>> {
    for key in KEYS {
        kms.create_key(key);
    }
    cluster_serving_passports(nodes, idp, section, Some(kms.endpoint())).await
}

/// `nodes` nodes on a manual clock that encrypt every op's payloads under the `crypto` section `section`,
/// reaching a key service at `kms_endpoint` if the section names one, serving Passports for the users of `idp`.
pub(crate) async fn cluster_serving_passports(
    nodes: usize,
    idp: &Issuer,
    section: String,
    kms_endpoint: Option<String>,
) -> Result<Cluster, Box<dyn Error>> {
    let mut options = with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(nodes));
    options.extra.options.encrypt_payloads = true;
    options.extra.sections = vec![section];
    options.extra.auth_lines = user_auth_lines(idp, &["subject"]);
    options.extra.listener_require_client_auth = Some(true);
    options.extra.kms_endpoint = kms_endpoint;
    let cluster = cluster_with(options).await?;
    let pushed = cluster
        .push_everywhere(
            0,
            passport_contract::PACKAGE,
            passport_contract::DESCRIPTOR_SET,
        )
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    Ok(cluster)
}

/// A call of `tenant`'s user, accepted by the node it was sent to; the caller's connection stays with it.
pub(crate) struct Sent {
    _caller: RawClient,
    pub(crate) stream: Invoke,
    pub(crate) id: String,
}

/// The header of a call of `op` for the user whose token is `token`, carrying `marker`, given the longest call a
/// node takes.
pub(crate) fn call_header(
    op: &str,
    token: &str,
    marker: &str,
) -> Result<InvokeClientFrame, Box<dyn Error>> {
    Ok(header_frame(CallHeader {
        timeout: Some(prost_types::Duration::try_from(LONGEST_CALL)?),
        ..header_for(op, marker, token)
    }))
}

/// The header of a call of `op` by a user of `tenant` that carries `marker`.
fn tenant_header(
    op: &str,
    idp: &Issuer,
    tenant: &str,
    marker: &str,
) -> Result<InvokeClientFrame, Box<dyn Error>> {
    let token = user_token_in(idp, &format!("user-of-{tenant}"), tenant)?;
    call_header(op, &token, marker)
}

/// A token of a user of `tenant`.
pub(crate) fn user_of(idp: &Issuer, tenant: &str) -> Result<String, Box<dyn Error>> {
    user_token_in(idp, &format!("user-of-{tenant}"), tenant)
}

/// The end of a `Vouch` call of a user of `tenant` that the node refused to admit.
pub(crate) async fn refused_vouch(
    cluster: &Cluster,
    idp: &Issuer,
    tenant: &str,
    marker: &str,
) -> Result<Final, Box<dyn Error>> {
    let caller = cluster.raw_client(0).await?;
    let mut stream = caller.invoke();
    stream
        .send(tenant_header(Passports::VOUCH, idp, tenant, marker)?)
        .await?;
    final_of(&mut stream).await
}

/// Sends a `Vouch` call of a user of `tenant` that carries `marker` to `node` and answers once it is accepted.
pub(crate) async fn vouch(
    cluster: &Cluster,
    idp: &Issuer,
    node: usize,
    tenant: &str,
    marker: &str,
) -> Result<Sent, Box<dyn Error>> {
    sent(Passports::VOUCH, cluster, idp, node, tenant, marker).await
}

/// As [`vouch`], a `Greet` call: an op whose data keys are those of its own scope.
pub(crate) async fn greet(
    cluster: &Cluster,
    idp: &Issuer,
    node: usize,
    tenant: &str,
    marker: &str,
) -> Result<Sent, Box<dyn Error>> {
    sent(Passports::GREET, cluster, idp, node, tenant, marker).await
}

/// Answers once the watch of `call`'s party is open on `node`. A watch the Backend has not subscribed by the time the
/// node's manual clock passes its bound polls instead, and a poll on a clock nobody moves again never comes: a
/// scenario that moves the clock, and then reads the end of a call, waits for the watch of that call first.
pub(crate) async fn until_watched(
    cluster: &Cluster,
    node: usize,
    call: &Sent,
) -> Result<(), Box<dyn Error>> {
    cluster
        .until_exactly_instances_live(
            node,
            &ostrel_core::armed_waits::instance_label(
                ostrel_core::armed_waits::CALL_WATCH_LABEL,
                &call.id,
            ),
            1,
        )
        .await?;
    Ok(())
}

async fn sent(
    op: &str,
    cluster: &Cluster,
    idp: &Issuer,
    node: usize,
    tenant: &str,
    marker: &str,
) -> Result<Sent, Box<dyn Error>> {
    let caller = cluster.raw_client(node).await?;
    let mut stream = caller.invoke();
    stream.send(tenant_header(op, idp, tenant, marker)?).await?;
    let id = accepted_call_id(&mut stream).await?.to_string();
    Ok(Sent {
        _caller: caller,
        stream,
        id,
    })
}
