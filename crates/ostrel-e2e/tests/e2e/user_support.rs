//! What the scenarios of milestone M4 share: an identity provider the nodes trust for end users, the tokens it
//! signs, a cluster whose listener serves callers that hold a user token alone, and the Passports contract.

use ostrel_contract_fixtures::passport_contract::{self, Passports, pb};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::issuer::{Issuer, now_seconds};
use ostrel_e2e::node_config::Extra;
use ostrel_gateway_proto::ostrel::gateway::v1::{CallHeader, Register};
use prost::Message as _;
use serde_json::{Value, json};
use std::error::Error;

use crate::support::{cluster_with, options};

/// The audience the nodes require of a user token.
pub(crate) const USER_AUDIENCE: &str = "ostrel-api";

/// What a scenario of M4 needs of the nodes it starts.
pub(crate) struct Users<'a> {
    pub(crate) idp: &'a Issuer,
    /// The attributes a user token must yield, or its call is refused.
    pub(crate) required: &'a [&'a str],
    /// Whether the listener that serves the calls requires a client token.
    pub(crate) require_client_auth: bool,
    pub(crate) nodes: usize,
    pub(crate) extra: Extra,
}

impl<'a> Users<'a> {
    pub(crate) fn of(idp: &'a Issuer) -> Self {
        Self {
            idp,
            required: &["subject"],
            require_client_auth: false,
            nodes: 1,
            extra: Extra::default(),
        }
    }
}

pub(crate) fn user_auth_lines(idp: &Issuer, required: &[&str]) -> Vec<String> {
    vec![format!(
        "  user:\n    issuers:\n      - name: idp\n        issuer: {issuer}\n        jwks_uri: {jwks}\n        audiences: [{USER_AUDIENCE}]\n        attributes:\n          subject: claims.sub\n          tenant: claims.tenant\n        required_attributes: [{required}]",
        issuer = idp.issuer(),
        jwks = idp.jwks_uri(),
        required = required.join(", "),
    )]
}

/// A cluster that trusts `users.idp` for end users, serving the Passports contract besides the others.
pub(crate) async fn cluster_of_users(users: Users<'_>) -> Result<Cluster, Box<dyn Error>> {
    let mut extra = users.extra;
    extra
        .auth_lines
        .extend(user_auth_lines(users.idp, users.required));
    extra.listener_require_client_auth = Some(users.require_client_auth);
    let cluster = cluster_with(ClusterOptions {
        extra,
        ..options(users.nodes)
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
    Ok(cluster)
}

const AN_HOUR: u64 = 3600;

/// The claims of a valid token of `subject` from `idp`, with a `tenant` claim where one is named.
pub(crate) fn claims(
    idp: &Issuer,
    subject: &str,
    tenant: Option<&str>,
) -> Result<Value, Box<dyn Error>> {
    let now = now_seconds()?;
    let mut claims = json!({
        "iss": idp.issuer(),
        "aud": USER_AUDIENCE,
        "sub": subject,
        "iat": now,
        "exp": now + AN_HOUR,
    });
    if let (Some(tenant), Some(object)) = (tenant, claims.as_object_mut()) {
        let _earlier = object.insert("tenant".to_owned(), json!(tenant));
    }
    Ok(claims)
}

/// `claims` with the claim `name` set to `value`.
pub(crate) fn with_claim(mut claims: Value, name: &str, value: Value) -> Value {
    if let Some(object) = claims.as_object_mut() {
        let _earlier = object.insert(name.to_owned(), value);
    }
    claims
}

/// A valid user token of `subject`.
pub(crate) fn user_token(idp: &Issuer, subject: &str) -> Result<String, Box<dyn Error>> {
    Ok(idp.mint(&claims(idp, subject, None)?)?)
}

/// A valid user token of `subject` whose `tenant` claim is `tenant`.
pub(crate) fn user_token_in(
    idp: &Issuer,
    subject: &str,
    tenant: &str,
) -> Result<String, Box<dyn Error>> {
    Ok(idp.mint(&claims(idp, subject, Some(tenant))?)?)
}

pub(crate) fn visit(visit_id: &str) -> Vec<u8> {
    pb::Visit {
        visit_id: visit_id.to_owned(),
    }
    .encode_to_vec()
}

/// A header of a call of `op` on behalf of the user whose token is `token`.
pub(crate) fn header_for(op: &str, visit_id: &str, token: &str) -> CallHeader {
    CallHeader {
        on_behalf_of: token.to_owned(),
        ..ostrel_e2e::raw_client::call_header(op, visit(visit_id))
    }
}

/// The registration of a Responder serving every op of the Passports contract.
pub(crate) fn passports_registration(reg_ref: &str, group: &str, capacity: u32) -> Register {
    Register {
        reg_ref: reg_ref.to_owned(),
        group: group.to_owned(),
        ops: [
            Passports::GREET,
            Passports::RESERVE,
            Passports::STAMP,
            Passports::VOUCH,
        ]
        .map(str::to_owned)
        .to_vec(),
        capacity,
        descriptor_set: passport_contract::DESCRIPTOR_SET.to_vec(),
        descriptor_hash: passport_contract::CONTENT_HASH.to_owned(),
        ..Register::default()
    }
}

/// The response a Responder of the Passports contract gives a visit.
pub(crate) fn pass(visit_id: &str) -> Vec<u8> {
    pb::Pass {
        visit_id: visit_id.to_owned(),
    }
    .encode_to_vec()
}

/// The result of an attempt that answers with `visit_id`.
pub(crate) fn pass_result(
    attempt: &ostrel_gateway_proto::ostrel::gateway::v1::AttemptRef,
    visit_id: &str,
) -> ostrel_gateway_proto::ostrel::gateway::v1::SessionClientFrame {
    use ostrel_gateway_proto::ostrel::gateway::v1::{Result as WireResult, result as wire_result};
    crate::session::frame(
        ostrel_gateway_proto::ostrel::gateway::v1::session_client_frame::Frame::Result(
            WireResult {
                r#ref: Some(attempt.clone()),
                result: Some(wire_result::Result::Payload(pass(visit_id))),
            },
        ),
    )
}

/// The result of an attempt that fails.
pub(crate) fn failure_result(
    attempt: &ostrel_gateway_proto::ostrel::gateway::v1::AttemptRef,
) -> ostrel_gateway_proto::ostrel::gateway::v1::SessionClientFrame {
    use ostrel_gateway_proto::ostrel::gateway::v1::{
        Failure, Result as WireResult, result as wire_result,
    };
    crate::session::frame(
        ostrel_gateway_proto::ostrel::gateway::v1::session_client_frame::Frame::Result(
            WireResult {
                r#ref: Some(attempt.clone()),
                result: Some(wire_result::Result::Failure(Failure {
                    detail: "the handler failed".to_owned(),
                    detail_code: String::new(),
                })),
            },
        ),
    )
}
