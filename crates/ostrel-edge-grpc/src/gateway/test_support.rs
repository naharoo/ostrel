//! The node a gateway unit test serves with: a client auth with fixed Clients, the Listener they reach it
//! on, and the clock their tokens are read against.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{CelCompiler, CelLimits};
use ostrel_auth::client::{ClientSecret, TokenEndpointLimits, TokenRequest};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_config::{
    AuthzDefaults, CelLimitsConfig, HostPort, KeepaliveConfig, ListenerConfig, ListenerKind,
    TenancyConfig,
};
use ostrel_core::admission::caller::CallerAuth;

use crate::WallClock;
use crate::oauth::test_support::{NOW, at, client_auth};

/// The Client every fixture authenticates as.
pub(crate) const CLIENT: &str = "legacy-batch";
/// Its secret in the fixture's client registry.
const SECRET: &str = "s3cr3t";

pub(crate) fn listener() -> ListenerConfig {
    ListenerConfig {
        name: "internal".to_owned(),
        kind: ListenerKind::Grpc,
        bind: HostPort::all_interfaces(7700),
        tls: None,
        expose: vec!["internal".to_owned()],
        require_client_auth: true,
        accept_user_auth: true,
        serve_oauth: None,
        max_connections: 10_000,
        max_concurrent_streams_per_connection: 1_000,
        keepalive: KeepaliveConfig::default(),
        trusted_proxies: Vec::new(),
        http: None,
    }
}

fn cel_compiler() -> CelCompiler {
    CelCompiler::new(
        CelLimits::try_from(&CelLimitsConfig::default()).expect("the default limits hold"),
    )
}

pub(crate) fn caller_auth() -> CallerAuth {
    let cel = cel_compiler();
    CallerAuth::new(
        Arc::new(client_auth()),
        TenantExpression::compile(&cel, &TenancyConfig::default()).expect("the tenancy compiles"),
        AuthzDefaultRules::compile(&cel, &AuthzDefaults::default())
            .expect("the default authz rules compile"),
    )
}

/// A clock fixed at the instant the fixtures issue their tokens at.
pub(crate) fn fixed_clock() -> WallClock {
    Arc::new(|| at(NOW))
}

/// The instant the fixtures' clock stands at.
pub(crate) fn now() -> SystemTime {
    at(NOW)
}

/// An access token of [`CLIENT`], issued at [`now`].
pub(crate) async fn access_token() -> String {
    let auth = client_auth();
    let request = TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        scope: None,
        client_id: Some(CLIENT.to_owned()),
        client_secret: Some(ClientSecret::new(SECRET.to_owned())),
        client_assertion_type: None,
        client_assertion: None,
        basic_credentials: None,
    };
    auth.issue_token(&request, &TokenEndpointLimits::default(), now())
        .await
        .expect("the fixture's Client gets a token")
        .token
        .expose()
        .to_owned()
}
