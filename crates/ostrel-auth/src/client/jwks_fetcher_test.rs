use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::jwt::JwkError;
use crate::test_support::{TestKey, k8s_federation_entry};

/// Serves one canned response per connection, in order, and records each request head.
struct CannedServer {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl CannedServer {
    async fn start(responses: Vec<(u16, &'static str, String)>) -> Self {
        Self::start_with(|_| responses).await
    }

    async fn start_with(responses: impl FnOnce(&str) -> Vec<(u16, &'static str, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let responses = responses(&base);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        tokio::spawn(async move {
            for (status, extra_header, body) in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).await.unwrap();
                    head.push(byte[0]);
                }
                recorded
                    .lock()
                    .unwrap()
                    .push(String::from_utf8(head).unwrap());
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{extra_header}\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        Self { base, requests }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

fn jwks_body() -> String {
    json!({"keys": [TestKey::ed25519(1).public_jwk("k1")]}).to_string()
}

fn source(issuer: &str, jwks_uri: Option<String>) -> JwksSource {
    JwksSource {
        issuer: issuer.to_owned(),
        jwks_uri,
        ca_certificate_pem: None,
        bearer_token_file: None,
    }
}

fn fetcher(source: JwksSource) -> HttpJwksFetcher {
    HttpJwksFetcher::new(source, Duration::from_secs(5)).unwrap()
}

#[tokio::test]
async fn fetch_reads_the_key_set_at_the_jwks_uri() {
    let server = CannedServer::start(vec![(200, "", jwks_body())]).await;
    let keys = fetcher(source(&server.base, Some(format!("{}/keys", server.base))))
        .fetch()
        .await
        .unwrap();
    assert!(keys.contains_kid(Some("k1")));
    assert!(server.requests()[0].starts_with("GET /keys HTTP/1.1\r\n"));
}

#[tokio::test]
async fn fetch_discovers_the_jwks_uri_from_the_issuer_metadata() {
    let server = CannedServer::start_with(|base| {
        vec![
            (
                200,
                "",
                json!({"issuer": base, "jwks_uri": format!("{base}/openid/v1/jwks")}).to_string(),
            ),
            (200, "", jwks_body()),
        ]
    })
    .await;
    let keys = fetcher(source(&format!("{}/", server.base), None))
        .fetch()
        .await
        .unwrap();
    assert!(keys.contains_kid(Some("k1")));
    let requests = server.requests();
    assert!(
        requests[0].starts_with("GET /.well-known/openid-configuration HTTP/1.1\r\n"),
        "{requests:?}"
    );
    assert!(
        requests[1].starts_with("GET /openid/v1/jwks HTTP/1.1\r\n"),
        "{requests:?}"
    );
}

#[tokio::test]
async fn fetch_rejects_discovery_metadata_without_a_jwks_uri() {
    let server = CannedServer::start(vec![(200, "", json!({"issuer": "x"}).to_string())]).await;
    let error = fetcher(source(&server.base, None))
        .fetch()
        .await
        .unwrap_err();
    assert_eq!(
        error,
        JwksFetchError::InvalidDiscoveryDocument {
            url: format!("{}/.well-known/openid-configuration", server.base)
        }
    );
}

#[tokio::test]
async fn fetch_sends_the_bearer_token_read_from_its_file_on_every_fetch() {
    let token_file =
        std::env::temp_dir().join(format!("ostrel-auth-jwks-token-{}", std::process::id()));
    std::fs::write(&token_file, "first-token\n").unwrap();
    let server = CannedServer::start(vec![(200, "", jwks_body()), (200, "", jwks_body())]).await;
    let mut jwks_source = source(&server.base, Some(format!("{}/keys", server.base)));
    jwks_source.bearer_token_file = Some(token_file.clone());
    let fetcher = fetcher(jwks_source);
    fetcher.fetch().await.unwrap();
    std::fs::write(&token_file, "second-token").unwrap();
    fetcher.fetch().await.unwrap();
    let requests = server.requests();
    assert!(
        requests[0]
            .to_lowercase()
            .contains("authorization: bearer first-token\r\n"),
        "{requests:?}"
    );
    assert!(
        requests[1]
            .to_lowercase()
            .contains("authorization: bearer second-token\r\n"),
        "{requests:?}"
    );
}

#[tokio::test]
async fn fetch_reports_an_unreadable_bearer_token_file() {
    let missing = PathBuf::from("/nonexistent/ostrel/token");
    let mut jwks_source = source(
        "http://127.0.0.1:9",
        Some("http://127.0.0.1:9/keys".to_owned()),
    );
    jwks_source.bearer_token_file = Some(missing.clone());
    assert_eq!(
        fetcher(jwks_source).fetch().await.unwrap_err(),
        JwksFetchError::BearerTokenUnreadable {
            path: missing,
            kind: io::ErrorKind::NotFound
        }
    );
}

#[tokio::test]
async fn fetch_reports_a_non_success_status() {
    let server = CannedServer::start(vec![(503, "", String::new())]).await;
    let url = format!("{}/keys", server.base);
    let error = fetcher(source(&server.base, Some(url.clone())))
        .fetch()
        .await
        .unwrap_err();
    assert_eq!(error, JwksFetchError::Status { url, status: 503 });
}

#[tokio::test]
async fn fetch_does_not_follow_redirects() {
    let server = CannedServer::start(vec![(
        302,
        "location: http://169.254.169.254/latest/meta-data\r\n",
        String::new(),
    )])
    .await;
    let url = format!("{}/keys", server.base);
    let error = fetcher(source(&server.base, Some(url.clone())))
        .fetch()
        .await
        .unwrap_err();
    assert_eq!(error, JwksFetchError::Status { url, status: 302 });
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn fetch_reports_a_document_that_is_not_a_key_set() {
    let server = CannedServer::start(vec![(200, "", "[]".to_owned())]).await;
    let url = format!("{}/keys", server.base);
    let error = fetcher(source(&server.base, Some(url.clone())))
        .fetch()
        .await
        .unwrap_err();
    assert_eq!(
        error,
        JwksFetchError::InvalidDocument {
            url,
            source: JwkError::NotAJwksDocument
        }
    );
}

#[tokio::test]
async fn fetch_reports_a_connection_failure() {
    let held = tokio::net::TcpSocket::new_v4().unwrap();
    held.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let url = format!("http://{}/keys", held.local_addr().unwrap());
    assert_eq!(
        fetcher(source("http://unused", Some(url.clone())))
            .fetch()
            .await
            .unwrap_err(),
        JwksFetchError::Unreachable { url }
    );
}

const CA_PEM: &str = "-----BEGIN CERTIFICATE-----
MIIBZzCCAQ6gAwIBAgIUfCbX3udtwF72fvWKn5xUtYNeToUwCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOb3N0cmVsLXRlc3QtY2EwIBcNMjYxMjAzMTc0MjAzWhgPMjEy
NjExMDkxNzQyMDNaMBkxFzAVBgNVBAMMDm9zdHJlbC10ZXN0LWNhMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEwxAt02uGXjddGcrVm6FqVJdgsPArULNiInbQI6cM
XSTFDbCRMyGKYXxkkw0M66wpyhaMCzGXmUtew5qv6HrZ1qMyMDAwHQYDVR0OBBYE
FCbc8YSXNTbwni4WdR7uF2WM2dEyMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0E
AwIDRwAwRAIgNtU8h+PxHh9VTq4yP6kuM3LG5C7ZW8VCiLMpEvihdTwCIEuM30XP
8SNnqWHxt3Vec2pF+O0kePw6/JGD13h2UdYP
-----END CERTIFICATE-----
";

#[test]
fn new_accepts_a_pem_ca_certificate() {
    let mut jwks_source = source("https://issuer.example", None);
    jwks_source.ca_certificate_pem = Some(CA_PEM.as_bytes().to_vec());
    HttpJwksFetcher::new(jwks_source, Duration::from_secs(5)).unwrap();
}

#[test]
fn for_federation_entry_reads_the_ca_file() {
    let ca_file = std::env::temp_dir().join(format!("ostrel-auth-ca-{}.pem", std::process::id()));
    std::fs::write(&ca_file, CA_PEM).unwrap();
    let mut entry = k8s_federation_entry();
    entry.jwks_ca_file = Some(ca_file);
    HttpJwksFetcher::for_federation_entry(&entry, Duration::from_secs(5)).unwrap();
}

#[test]
fn new_rejects_a_ca_certificate_that_is_not_pem() {
    let mut jwks_source = source("https://issuer.example", None);
    jwks_source.ca_certificate_pem = Some(b"not a certificate".to_vec());
    let error = HttpJwksFetcher::new(jwks_source, Duration::from_secs(5)).unwrap_err();
    assert!(matches!(error, JwksFetcherBuildError::InvalidCaCertificate));
}

#[test]
fn for_federation_entry_reports_an_unreadable_ca_file() {
    let mut entry = k8s_federation_entry();
    entry.jwks_ca_file = Some(PathBuf::from("/nonexistent/ca.crt"));
    let error = HttpJwksFetcher::for_federation_entry(&entry, Duration::from_secs(5)).unwrap_err();
    assert!(matches!(
        error,
        JwksFetcherBuildError::CaCertificateUnreadable {
            path,
            kind: io::ErrorKind::NotFound,
        } if path == Path::new("/nonexistent/ca.crt")
    ));
}

#[test]
fn for_federation_entry_builds_a_fetcher_for_the_entry_endpoints() {
    let fetcher =
        HttpJwksFetcher::for_federation_entry(&k8s_federation_entry(), Duration::from_secs(5))
            .unwrap();
    assert_eq!(
        format!("{fetcher:?}"),
        r#"HttpJwksFetcher { issuer: "https://kubernetes.default.svc.cluster.local", jwks_uri: Some("https://kubernetes.default.svc/openid/v1/jwks"), bearer_token_file: None, .. }"#
    );
}

#[tokio::test]
async fn fetch_reports_an_endpoint_that_does_not_answer_in_time() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/keys", listener.local_addr().unwrap());
    let silent = tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.unwrap();
        std::future::pending::<()>().await;
    });
    let fetcher = HttpJwksFetcher::new(
        source("http://unused", Some(url.clone())),
        Duration::from_millis(200),
    )
    .unwrap();
    assert_eq!(
        fetcher.fetch().await.unwrap_err(),
        JwksFetchError::TimedOut { url }
    );
    silent.abort();
}

#[tokio::test]
async fn fetch_reports_a_jwks_uri_that_is_not_a_url() {
    assert_eq!(
        fetcher(source("http://unused", Some("not a url".to_owned())))
            .fetch()
            .await
            .unwrap_err(),
        JwksFetchError::Request {
            url: "not a url".to_owned()
        }
    );
}

#[tokio::test]
async fn into_fetch_key_set_fetches_on_every_call() {
    let server = CannedServer::start(vec![(200, "", jwks_body()), (503, "", String::new())]).await;
    let url = format!("{}/keys", server.base);
    let fetch = fetcher(source(&server.base, Some(url.clone()))).into_fetch_key_set();
    assert_eq!(
        fetch().await.map(|keys| keys.contains_kid(Some("k1"))),
        Ok(true)
    );
    assert_eq!(
        fetch().await.unwrap_err(),
        JwksFetchError::Status { url, status: 503 }
    );
}

#[tokio::test]
async fn fetch_reports_a_body_cut_short() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/keys", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut head = [0u8; 1024];
        let _read = stream.read(&mut head).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\nconnection: close\r\n\r\n{}")
            .await
            .unwrap();
    });
    assert_eq!(
        fetcher(source("http://unused", Some(url.clone())))
            .fetch()
            .await
            .unwrap_err(),
        JwksFetchError::Request { url }
    );
    server.await.unwrap();
}

#[test]
fn new_rejects_pem_blocks_that_do_not_hold_certificates() {
    for pem in [
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
        "-----BEGIN CERTIFICATE-----\nMIIBZzCCAQ6g\n",
    ] {
        let mut jwks_source = source("https://issuer.example", None);
        jwks_source.ca_certificate_pem = Some(pem.as_bytes().to_vec());
        let error = HttpJwksFetcher::new(jwks_source, Duration::from_secs(5)).unwrap_err();
        assert!(
            matches!(error, JwksFetcherBuildError::InvalidCaCertificate),
            "{pem}"
        );
    }
}
