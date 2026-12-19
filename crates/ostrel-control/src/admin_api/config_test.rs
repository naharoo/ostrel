use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::{Method, Request, StatusCode};
use ostrel_config::{CanonicalConfig, ClusterConfig, SecretSource};
use ostrel_core::audit::AuditLog;
use ostrel_gateway_proto::identifiers::Ts;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::admin_api::{AdminApiState, AdminReads, ReadError, router};

use crate::admin_api::test_support::{
    CapturedLog, Queries, admin_token, control_auth, now, operator_token, roleless_token,
    scripted_check, scripted_push, scripted_read, unreachable_reads, unreachable_writes,
    viewer_token,
};

const CONFIG: &str = "\
cluster:
  name: test
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
";

struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    bytes: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap()
    }
}

pub(crate) fn canonical(yaml: &str) -> CanonicalConfig {
    CanonicalConfig::of(&ClusterConfig::from_yaml(yaml).unwrap()).unwrap()
}

fn app(
    answer: impl Fn() -> Result<CanonicalConfig, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<()>) {
    let (config, queries) = scripted_read(answer);
    let (check, _) = scripted_check(|| unreachable!("no check is asked"));
    let (push, _) = scripted_push(|| unreachable!("no push is asked"));
    let router = router(AdminApiState {
        source: crate::admin_api::test_support::source(1_000, &[]),
        failures: ostrel_core::auth_failures::AuthFailures::default(),
        auth: Arc::new(control_auth()),
        check,
        push,
        now: Arc::new(now),
        audit: Arc::new(AuditLog::log_only(Arc::new(|| {
            Some(Ts::try_from(1_800_000_000_000_000).unwrap())
        }))),
        writes: unreachable_writes(),
        reads: AdminReads {
            config,
            ..unreachable_reads()
        },
    });
    (router, queries)
}

fn get(token: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method(Method::GET).uri("/api/v1/config");
    if let Some(token) = token {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }
    request.body(Body::empty()).unwrap()
}

async fn send(app: Router, mut request: Request<Body>) -> Answer {
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        40_000,
    )));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec();
    Answer {
        status,
        headers,
        bytes,
    }
}

#[tokio::test]
async fn an_admin_gets_the_canonical_config_and_its_hash() {
    let served = canonical(CONFIG);
    let expected = served.clone();
    let (app, queries) = app(move || Ok(expected.clone()));
    let token = admin_token();

    let answer = send(app, get(Some(token.expose()))).await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.headers.get(CONTENT_TYPE).unwrap(),
        "application/json"
    );
    assert_eq!(queries.received().len(), 1);
    let body = answer.json();
    assert_eq!(body["hash"], json!(served.hash()));
    assert_eq!(body["config"]["cluster"], json!({"name": "test"}));
}

#[tokio::test]
async fn the_document_served_is_exactly_the_bytes_the_hash_is_of() {
    let served = canonical(CONFIG);
    let expected = served.clone();
    let (app, _queries) = app(move || Ok(expected.clone()));
    let token = admin_token();

    let answer = send(app, get(Some(token.expose()))).await;

    let mut want = br#"{"config":"#.to_vec();
    want.extend_from_slice(served.bytes());
    want.extend_from_slice(format!(r#","hash":"{}"}}"#, served.hash()).as_bytes());
    assert_eq!(
        String::from_utf8(answer.bytes).unwrap(),
        String::from_utf8(want).unwrap()
    );
}

#[tokio::test]
async fn an_operator_asking_for_the_config_is_refused_and_the_refusal_is_audited() {
    let served = canonical(CONFIG);
    let (app, queries) = app(move || Ok(served.clone()));
    let token = operator_token();
    let log = CapturedLog::default();

    let answer = {
        let _guard = log.guard();
        send(app, get(Some(token.expose()))).await
    };

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(
        answer.headers.get(CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );
    assert_eq!(
        answer.json()["detail"],
        "the `admin` role is required and the bearer token grants `operator`"
    );
    assert_eq!(queries.received().len(), 0);
    let audited = log.text();
    assert!(audited.contains("action=control.denied"), "{audited}");
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(
        audited.contains(
            "details=detail=GET /api/v1/config needs the `admin` role and the bearer token grants `operator`"
        ),
        "{audited}"
    );
}

#[tokio::test]
async fn a_viewer_asking_for_the_config_is_refused() {
    let served = canonical(CONFIG);
    let (app, queries) = app(move || Ok(served.clone()));
    let token = viewer_token();

    let answer = send(app, get(Some(token.expose()))).await;

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received().len(), 0);
}

#[tokio::test]
async fn a_token_that_grants_no_role_is_refused_the_config() {
    let served = canonical(CONFIG);
    let (app, queries) = app(move || Ok(served.clone()));
    let token = roleless_token();

    let answer = send(app, get(Some(token.expose()))).await;

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received().len(), 0);
}

#[tokio::test]
async fn a_request_without_a_token_for_the_config_is_unauthorized() {
    let served = canonical(CONFIG);
    let (app, queries) = app(move || Ok(served.clone()));

    let answer = send(app, get(None)).await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers.get(WWW_AUTHENTICATE).unwrap(), "Bearer");
    assert_eq!(queries.received().len(), 0);
}

#[tokio::test]
async fn a_config_that_cannot_be_read_is_a_problem() {
    let (app, _queries) = app(|| {
        Err(ReadError::Internal(
            "the config could not be read".to_owned(),
        ))
    });
    let token = admin_token();

    let answer = send(app, get(Some(token.expose()))).await;

    assert_eq!(answer.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(answer.json()["detail"], "the config could not be read");
}

#[tokio::test]
async fn no_secret_value_is_in_the_answer() {
    let directory = std::env::temp_dir().join(format!(
        "ostrel-control-config-secrets-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let signing_keys: PathBuf = directory.join("signing-keys");
    let planted = "planted-signing-keys-value";
    std::fs::write(&signing_keys, planted).unwrap();
    let yaml = format!(
        "{CONFIG}auth:\n  client:\n    issuer: https://ostrel.example.com\n    signing_keys_file: {}\n",
        signing_keys.display()
    );
    let config = ClusterConfig::from_yaml(&yaml).unwrap();
    let resolved = config.secret_references()[0]
        .reference
        .resolve(&SecretSource::PROCESS)
        .unwrap();
    assert_eq!(resolved.expose_str(), Ok(planted));
    let served = CanonicalConfig::of(&config).unwrap();
    let (app, _queries) = app(move || Ok(served.clone()));
    let token = admin_token();

    let answer = send(app, get(Some(token.expose()))).await;

    let body = String::from_utf8(answer.bytes).unwrap();
    assert!(!body.contains(planted), "{body}");
    assert!(body.contains(&signing_keys.display().to_string()), "{body}");
    std::fs::remove_dir_all(&directory).unwrap();
}
