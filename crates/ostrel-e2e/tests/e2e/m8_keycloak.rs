//! End users who sign in to a real Keycloak: its RS256 access tokens are admitted at a public listener, a node
//! learns the key a rotation adds from the issuer's own key set, and a key the issuer no longer publishes stops being
//! trusted once the node has the key set that lacks it.
//!
//! These scenarios start a Keycloak container, which is large and slow, so they run only on a machine that opts in
//! with `OSTREL_E2E_KEYCLOAK=1`; elsewhere each says so and ends. The login is the password grant of the realm's token
//! endpoint: the issuer, its signatures and its key set are real, and the node (a resource server) does not see how a
//! token was obtained, so a scripted browser form would add a Firefox to every scenario and no check of the node.
//!
//! Time is the wall clock, which Keycloak's `exp` and the node's check both read. Nothing orders on it: the key set is
//! refreshed by time only after an hour (out of reach), and a token with an unknown `kid` is fetched for at once
//! (`min_refetch_interval` of a millisecond, which the several requests of a rotation always exceed).

use std::error::Error;

use ostrel_contract_fixtures::passport_contract::{self, Passports, pb};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::keycloak::{
    self, AUDIENCE, CALLER_CLIENT, FIRST_KEY, Keycloak, OTHER_AUDIENCE, OTHER_CLIENT, USER_ID,
    token_claims, token_header,
};
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::raw_client::RawClient;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, OutcomeCode as WireCode, RejectReason as WireReason,
    session_server_frame,
};
use prost::Message as _;
use serde_json::Value;

use crate::admission::{header_frame, refused};
use crate::session::{Answer, Session, grant_credits, next_frame, open, register};
use crate::support::{Test, accepted_call_id, cluster_with, final_of, options};
use crate::user_support::{header_for, pass_result, passports_registration};

/// A node holds a key set for an hour before it fetches it again: out of reach of a scenario.
const KEY_SET_REFRESH: &str = "1h";
/// The shortest wait the config accepts between two fetches for an unknown `kid`.
const SHORTEST_REFETCH: &str = "1ms";
const SECOND_KEY: &str = "signing-2";

#[expect(
    clippy::print_stderr,
    reason = "a scenario that is skipped on this machine has nowhere else to say why"
)]
fn opted_in(scenario: &str) -> bool {
    let wanted = keycloak::enabled();
    if !wanted {
        eprintln!(
            "{scenario}: skipped, set {}=1 to run it against a Keycloak container",
            keycloak::OPT_IN_VAR
        );
    }
    wanted
}

/// A Keycloak, a node that trusts its realm for end users, and a Responder of the Passports contract on that node.
struct Rig {
    keycloak: Keycloak,
    cluster: Cluster,
    responder: Session,
    reg_id: String,
    caller: RawClient,
    calls: u32,
}

fn user_lines(keycloak: &Keycloak) -> Vec<String> {
    vec![format!(
        "  user:\n    issuers:\n      - name: keycloak\n        issuer: {issuer}\n        jwks_uri: {jwks}\n        audiences: [{AUDIENCE}]\n        algorithms: [RS256]\n        attributes:\n          subject: claims.sub\n        required_attributes: [subject]\n    jwks:\n      refresh_interval: {KEY_SET_REFRESH}\n      min_refetch_interval: {SHORTEST_REFETCH}",
        issuer = keycloak.issuer(),
        jwks = keycloak.jwks_uri(),
    )]
}

async fn rig() -> Result<Rig, Box<dyn Error>> {
    let keycloak = Keycloak::start().await?;
    let mut extra = Extra::default();
    extra.auth_lines.extend(user_lines(&keycloak));
    extra.listener_require_client_auth = Some(false);
    let cluster = cluster_with(ClusterOptions {
        extra,
        ..options(1)
    })
    .await?;
    let pushed = cluster
        .push_everywhere(
            0,
            passport_contract::PACKAGE,
            passport_contract::DESCRIPTOR_SET,
        )
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    let mut responder = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut responder, passports_registration("pass", "pass", 1)).await?
    else {
        return Err("the registration was refused".into());
    };
    let caller = RawClient::without_credentials(&cluster.node(0).data_endpoint())?;
    Ok(Rig {
        keycloak,
        cluster,
        responder,
        reg_id: registered.reg_id,
        caller,
        calls: 0,
    })
}

impl Rig {
    fn next_visit(&mut self) -> String {
        self.calls += 1;
        format!("v-{}", self.calls)
    }

    /// Makes a call on behalf of the user whose token is `token`, serves it, and gives the user the Responder was told
    /// of. The call must end `OK` with the Responder's answer.
    async fn completes(&mut self, token: &str) -> Result<Option<String>, Box<dyn Error>> {
        let visit_id = self.next_visit();
        grant_credits(&mut self.responder, &self.reg_id, 1).await?;
        let mut call = self.caller.invoke();
        call.send(header_frame(header_for(Passports::GREET, &visit_id, token)))
            .await?;
        accepted_call_id(&mut call).await?;
        let frame = next_frame(&mut self.responder).await?;
        let session_server_frame::Frame::Invocation(invocation) = frame else {
            return Err(format!("the Responder was given {frame:?}, no invocation").into());
        };
        let acting_user = invocation.user.map(|user| user.id);
        self.responder
            .send(pass_result(
                invocation.r#ref.as_ref().ok_or("no attempt")?,
                &visit_id,
            ))
            .await?;
        let acknowledged = next_frame(&mut self.responder).await?;
        let session_server_frame::Frame::ResultAck(ack) = acknowledged else {
            return Err(format!("the Responder was given {acknowledged:?}, no ack").into());
        };
        assert!(ack.accepted, "{ack:?}");
        let done = final_of(&mut call).await?;
        let outcome = done.outcome.ok_or("the call has no outcome")?;
        assert_eq!(outcome.code(), WireCode::Ok, "{outcome:?}");
        assert_eq!(
            pb::Pass::decode(done.payload.as_slice())?,
            pb::Pass { visit_id }
        );
        Ok(acting_user)
    }

    /// Makes a call on behalf of the user whose token is `token`, which the node must refuse `UNAUTHENTICATED`,
    /// executing nothing and writing nothing.
    async fn refuses(&mut self, token: &str) -> Test {
        let visit_id = self.next_visit();
        let outcome = refused(
            &self.cluster,
            &self.caller,
            header_for(Passports::GREET, &visit_id, token),
        )
        .await?;
        assert_eq!(
            (outcome.code(), outcome.executed(), outcome.reject_reason()),
            (
                WireCode::Rejected,
                WireExecuted::No,
                WireReason::Unauthenticated
            ),
            "{outcome:?}"
        );
        Ok(())
    }

    /// Adds [`SECOND_KEY`], which the realm signs with from now on.
    async fn rotate(&self) -> Test {
        self.keycloak.add_signing_key(SECOND_KEY, 200).await?;
        Ok(())
    }
}

fn kid_of(token: &str) -> Result<String, Box<dyn Error>> {
    token_header(token)
        .as_ref()
        .and_then(|header| header.get("kid"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "the token has no kid".into())
}

/// A caller with an RS256 token of a real Keycloak is admitted, the Responder is told the user the token names, and
/// the call completes; a token of the same user and realm for another audience is refused.
///
/// The mutation that fails it: the audience not compared, which admits the token of the other client.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_with_a_keycloak_rs256_token_is_admitted_and_its_call_completes() -> Test {
    if !opted_in("a_caller_with_a_keycloak_rs256_token_is_admitted_and_its_call_completes") {
        return Ok(());
    }
    let mut rig = rig().await?;
    let token = rig.keycloak.login(CALLER_CLIENT).await?;
    let header = token_header(&token).ok_or("the token has no header")?;
    let claims = token_claims(&token).ok_or("the token has no claims")?;
    assert_eq!(header["alg"], "RS256");
    assert_eq!(claims["iss"], rig.keycloak.issuer());
    assert_eq!(claims["sub"], USER_ID);
    assert!(
        rig.keycloak
            .published_key_ids()
            .await?
            .contains(&kid_of(&token)?),
        "the realm signs with a key it publishes"
    );

    let acting_user = rig.completes(&token).await?;

    assert_eq!(acting_user.as_deref(), Some(USER_ID));
    let without_the_audience = rig.keycloak.login(OTHER_CLIENT).await?;
    assert_eq!(
        token_claims(&without_the_audience).ok_or("no claims")?["aud"],
        OTHER_AUDIENCE,
        "the token is the realm's, for another audience"
    );
    rig.refuses(&without_the_audience).await?;
    rig.completes(&token).await?;
    Ok(())
}

/// After a rotation, a token signed by the key the rotation added is admitted by a node that held only the first key:
/// the node fetched the issuer's key set again for the `kid` it did not know.
///
/// The mutation that fails it: no fetch for an unknown `kid` (the node refuses the new key until its key set is due).
#[tokio::test(flavor = "multi_thread")]
async fn after_a_key_rotation_a_token_signed_by_the_new_key_is_admitted() -> Test {
    if !opted_in("after_a_key_rotation_a_token_signed_by_the_new_key_is_admitted") {
        return Ok(());
    }
    let mut rig = rig().await?;
    let before = rig.keycloak.login(CALLER_CLIENT).await?;
    rig.completes(&before).await?;

    rig.rotate().await?;

    let after = rig.keycloak.login(CALLER_CLIENT).await?;
    assert_ne!(
        kid_of(&after)?,
        kid_of(&before)?,
        "the realm signs with the new key"
    );
    let acting_user = rig.completes(&after).await?;
    assert_eq!(acting_user.as_deref(), Some(USER_ID));
    Ok(())
}

/// A token signed by a key the realm retired but still publishes is admitted: the key set the issuer publishes decides.
/// The scenario shows that the node holds the whole published set, the retired key with the key that replaced it; that
/// the node adds no grace of its own is what the scenario of the withdrawn key shows.
///
/// The mutation that fails it: a node that keeps only one key of the set it fetched, which admits the token of the
/// current key and refuses the retired one at the last assertion.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_of_a_retired_key_the_issuer_still_publishes_is_admitted() -> Test {
    if !opted_in("a_token_of_a_retired_key_the_issuer_still_publishes_is_admitted") {
        return Ok(());
    }
    let mut rig = rig().await?;
    let retired = rig.keycloak.login(CALLER_CLIENT).await?;
    rig.completes(&retired).await?;
    rig.rotate().await?;
    rig.keycloak.retire_signing_key(FIRST_KEY).await?;
    let current = rig.keycloak.login(CALLER_CLIENT).await?;
    assert_ne!(kid_of(&current)?, kid_of(&retired)?);
    let published = rig.keycloak.published_key_ids().await?;
    assert_eq!(published.len(), 2);
    assert!(
        published.contains(&kid_of(&retired)?),
        "the realm still publishes the key it retired"
    );
    rig.completes(&current).await?;

    let acting_user = rig.completes(&retired).await?;

    assert_eq!(acting_user.as_deref(), Some(USER_ID));
    Ok(())
}

/// A token signed by a key the realm has stopped publishing is refused `UNAUTHENTICATED` once the node has the key set
/// that lacks it, though the token has not expired.
///
/// The mutation that fails it: a node that adds the keys of a fetch to the ones it holds instead of replacing them.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_of_a_key_the_issuer_stopped_publishing_is_refused_once_the_node_has_the_key_set_without_it()
-> Test {
    if !opted_in(
        "a_token_of_a_key_the_issuer_stopped_publishing_is_refused_once_the_node_has_the_key_set_without_it",
    ) {
        return Ok(());
    }
    let mut rig = rig().await?;
    let withdrawn = rig.keycloak.login(CALLER_CLIENT).await?;
    rig.completes(&withdrawn).await?;
    rig.rotate().await?;
    rig.keycloak.delete_signing_key(FIRST_KEY).await?;
    let current = rig.keycloak.login(CALLER_CLIENT).await?;
    assert_ne!(kid_of(&current)?, kid_of(&withdrawn)?);
    assert_eq!(
        rig.keycloak.published_key_ids().await?,
        vec![kid_of(&current)?],
        "the realm publishes the new key alone"
    );
    rig.completes(&current).await?;

    rig.refuses(&withdrawn).await?;

    rig.completes(&current).await?;
    Ok(())
}
