//! The node a gateway unit test serves with: a client auth with fixed Clients, and a use case of the call
//! lifecycle for each one, answering what the test programmed and remembering what it was asked.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{CelCompiler, CelLimits};
use ostrel_auth::client::{ClientSecret, TokenEndpointLimits, TokenRequest};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_config::{
    AuthzDefaults, CelLimitsConfig, HostPort, KeepaliveConfig, ListenerConfig, ListenerKind,
    TenancyConfig,
};
use ostrel_core::admission::caller::CallerAuth;
use ostrel_core::admission::rejection::AdmissionError;
use ostrel_core::admission::{AdmissionRequest, AdmittedCall};
use ostrel_core::attachments::{Attached, Attachment, CallLookup, CallRefused, Waiting};
use ostrel_core::cancellation::{CancelReason, CancelResult};
use ostrel_proto::identifiers::{CallId, NodeId};

use crate::WallClock;
use crate::gateway::use_cases::CallUseCases;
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

pub(crate) fn node_id() -> NodeId {
    "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"
        .parse()
        .expect("a node id")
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

/// An access token of [`CLIENT`], issued at [`NOW`].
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
    auth.issue_token(&request, &TokenEndpointLimits::default(), at(NOW))
        .await
        .expect("the fixture's Client gets a token")
        .token
        .expose()
        .to_owned()
}

/// What the fake use cases answer, in the order they are asked.
#[derive(Default)]
struct Programmed {
    admits: VecDeque<Result<AdmittedCall, AdmissionError>>,
    attaches: VecDeque<Result<Attached, CallRefused>>,
    polls: VecDeque<Result<Waiting, CallRefused>>,
    look_ups: VecDeque<Result<CallLookup, CallRefused>>,
    cancels: VecDeque<Result<CancelResult, CallRefused>>,
}

/// What the fake use cases were asked, in the order they were asked.
#[derive(Default)]
pub(crate) struct Asked {
    pub(crate) admitted: Vec<AdmissionRequest>,
    pub(crate) attached: Vec<(String, CallId, Option<Duration>)>,
    pub(crate) polled: Vec<Attachment>,
    pub(crate) looked_up: Vec<(String, CallId)>,
    pub(crate) cancelled: Vec<(String, CallId, CancelReason)>,
}

/// A node whose use cases answer what a test programmed and remember what they were asked.
#[derive(Clone, Default)]
pub(crate) struct FakeNode {
    programmed: Arc<Mutex<Programmed>>,
    asked: Arc<Mutex<Asked>>,
}

impl FakeNode {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn will_admit(&self, answer: Result<AdmittedCall, AdmissionError>) -> &Self {
        self.programmed().admits.push_back(answer);
        self
    }

    pub(crate) fn will_attach(&self, answer: Result<Attached, CallRefused>) -> &Self {
        self.programmed().attaches.push_back(answer);
        self
    }

    pub(crate) fn will_poll(&self, answer: Result<Waiting, CallRefused>) -> &Self {
        self.programmed().polls.push_back(answer);
        self
    }

    pub(crate) fn will_look_up(&self, answer: Result<CallLookup, CallRefused>) -> &Self {
        self.programmed().look_ups.push_back(answer);
        self
    }

    pub(crate) fn will_cancel(&self, answer: Result<CancelResult, CallRefused>) -> &Self {
        self.programmed().cancels.push_back(answer);
        self
    }

    pub(crate) fn asked(&self) -> std::sync::MutexGuard<'_, Asked> {
        self.asked.lock().expect("the fixture's lock holds")
    }

    fn programmed(&self) -> std::sync::MutexGuard<'_, Programmed> {
        self.programmed.lock().expect("the fixture's lock holds")
    }

    /// The use cases of this node, each answering the next thing the test programmed for it.
    pub(crate) fn use_cases(&self) -> CallUseCases {
        let admitting = self.clone();
        let attaching = self.clone();
        let polling = self.clone();
        let looking_up = self.clone();
        let cancelling = self.clone();
        CallUseCases {
            admit: Arc::new(move |request| {
                let node = admitting.clone();
                Box::pin(async move {
                    node.asked().admitted.push(request);
                    node.programmed()
                        .admits
                        .pop_front()
                        .expect("the test programmed an admission")
                })
            }),
            attach: Arc::new(move |party, call_id, timeout| {
                let node = attaching.clone();
                Box::pin(async move {
                    node.asked()
                        .attached
                        .push((party.client.id.clone(), call_id, timeout));
                    node.programmed()
                        .attaches
                        .pop_front()
                        .expect("the test programmed an attach")
                })
            }),
            poll: Arc::new(move |attachment| {
                let node = polling.clone();
                Box::pin(async move {
                    node.asked().polled.push(attachment);
                    node.programmed()
                        .polls
                        .pop_front()
                        .expect("the test programmed a poll")
                })
            }),
            look_up: Arc::new(move |party, call_id| {
                let node = looking_up.clone();
                Box::pin(async move {
                    node.asked()
                        .looked_up
                        .push((party.client.id.clone(), call_id));
                    node.programmed()
                        .look_ups
                        .pop_front()
                        .expect("the test programmed a lookup")
                })
            }),
            cancel: Arc::new(move |party, call_id, reason| {
                let node = cancelling.clone();
                Box::pin(async move {
                    node.asked()
                        .cancelled
                        .push((party.client.id.clone(), call_id, reason));
                    node.programmed()
                        .cancels
                        .pop_front()
                        .expect("the test programmed a cancel")
                })
            }),
        }
    }
}

/// The instant the fixtures' clock stands at.
pub(crate) fn now() -> SystemTime {
    at(NOW)
}
