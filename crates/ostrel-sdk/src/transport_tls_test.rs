//! The token request of a client verifies a TLS token endpoint against the authority it was given and against
//! nothing else: the request carries the client's secret, so a certificate any public authority signed for the
//! endpoint's host must not be enough to receive it.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use super::*;
use crate::config::{ClientId, ClientSecret};
use crate::token::TokenError;

const SECRET_FIELD: &str = "client_secret=s3cr3t";

/// A host name, a certificate for the IP address of the endpoint, and its private key.
struct Issued {
    cert_pem: String,
    key_pem: String,
}

fn issued_for_loopback() -> Issued {
    let issued = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])
        .expect("a certificate for the test's own endpoint");
    Issued {
        cert_pem: issued.cert.pem(),
        key_pem: issued.signing_key.serialize_pem(),
    }
}

fn written(name: &str, contents: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("{}-{name}", uuid::Uuid::now_v7()));
    std::fs::write(&path, contents).expect("the test's own file");
    path
}

fn grant() -> TokenForm {
    TokenForm::client_secret(
        &"legacy-batch".parse::<ClientId>().expect("a client id"),
        ClientSecret::try_from("s3cr3t".to_owned())
            .expect("a secret")
            .expose(),
    )
}

/// A TLS token endpoint of this test's own: the address, and how many requests that carried the client's
/// secret it was sent over a handshake that completed.
async fn tls_token_endpoint(issued: &Issued) -> (SocketAddr, Arc<AtomicUsize>) {
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(issued.cert_pem.as_bytes())
            .collect::<Result<_, _>>()
            .expect("the test's own certificate");
    let key = PrivateKeyDer::from_pem_slice(issued.key_pem.as_bytes()).expect("the test's own key");
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("protocol versions")
    .with_no_client_auth()
    .with_single_cert(chain, key)
    .expect("the test's own material");
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let address = listener.local_addr().expect("the test's own address");
    let secrets = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&secrets);
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _peer)) = listener.accept().await else {
                return;
            };
            let (acceptor, counted) = (acceptor.clone(), Arc::clone(&counted));
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let request = read_request(&mut tls).await;
                if request.contains(SECRET_FIELD) {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
                let body = r#"{"access_token": "at-1", "token_type": "Bearer", "expires_in": 900}"#;
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                drop(tls.write_all(answer.as_bytes()).await);
                drop(tls.shutdown().await);
            });
        }
    });
    (address, secrets)
}

/// The request as text, read through its headers and as much body as it says it has.
async fn read_request<Io: tokio::io::AsyncRead + Unpin>(io: &mut Io) -> String {
    let mut received = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let text = String::from_utf8_lossy(&received).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let wanted = head
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|length| length.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if body.len() >= wanted {
                return text;
            }
        }
        match io.read(&mut chunk).await {
            Ok(0) | Err(_) => return text,
            Ok(read) => received.extend_from_slice(&chunk[..read]),
        }
    }
}

fn endpoint_at(address: SocketAddr) -> Endpoint {
    format!("https://{address}/oauth2/token")
        .parse()
        .expect("the test's own endpoint")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_request_trusts_the_authority_it_was_given() {
    let issued = issued_for_loopback();
    let (address, secrets) = tls_token_endpoint(&issued).await;
    let authority = written("ostrel-sdk-token-authority.pem", &issued.cert_pem);
    let source = token_source_trusting(&endpoint_at(address), Some(&authority), Time::runtime());

    let answered = (source.ask)(grant()).await.expect("the endpoint answers");

    assert_eq!(answered.status, 200);
    assert_eq!(secrets.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_request_does_not_trust_an_endpoint_the_given_authority_did_not_sign() {
    let issued = issued_for_loopback();
    let (address, secrets) = tls_token_endpoint(&issued).await;
    let other = issued_for_loopback();
    let authority = written("ostrel-sdk-other-authority.pem", &other.cert_pem);
    let source = token_source_trusting(&endpoint_at(address), Some(&authority), Time::runtime());

    let refused = (source.ask)(grant())
        .await
        .expect_err("the endpoint is not the authority's");

    assert!(
        matches!(refused, TokenError::EndpointUnreachable { .. }),
        "{refused:?}"
    );
    assert_eq!(
        secrets.load(Ordering::SeqCst),
        0,
        "the secret reached an endpoint the authority did not vouch for"
    );
}

const CHILD_ENDPOINT: &str = "OSTREL_SDK_TEST_TOKEN_ENDPOINT";
const CHILD_AUTHORITY: &str = "OSTREL_SDK_TEST_TOKEN_AUTHORITY";
const CHILD_SYSTEM_ROOTS: &str = "SSL_CERT_FILE";

/// Runs only in the process of [`a_token_request_does_not_trust_the_system_roots_beside_the_authority_it_was_given`],
/// which gives it a system that trusts the endpoint and an authority that does not: it does nothing in any other.
/// The system's roots are a property of a process, so a test sees them replaced only in one it starts.
#[tokio::test(flavor = "multi_thread")]
async fn the_child_that_sees_a_system_trusting_the_endpoint() {
    let (Ok(endpoint), Ok(authority)) = (
        std::env::var(CHILD_ENDPOINT),
        std::env::var(CHILD_AUTHORITY),
    ) else {
        return;
    };
    let plain = reqwest::Client::new()
        .post(&endpoint)
        .send()
        .await
        .expect("the system trusts the endpoint, which is what makes the next request a test");
    assert_eq!(plain.status().as_u16(), 200);
    let endpoint: Endpoint = endpoint.parse().expect("the parent's endpoint");

    let source = token_source_trusting(&endpoint, Some(Path::new(&authority)), Time::runtime());
    let refused = (source.ask)(grant()).await;

    assert!(
        matches!(refused, Err(TokenError::EndpointUnreachable { .. })),
        "a client given an authority trusted what only the system trusts: {refused:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_request_does_not_trust_the_system_roots_beside_the_authority_it_was_given() {
    let issued = issued_for_loopback();
    let (address, secrets) = tls_token_endpoint(&issued).await;
    let system_roots = written("ostrel-sdk-system-roots.pem", &issued.cert_pem);
    let authority = written(
        "ostrel-sdk-unrelated-authority.pem",
        &issued_for_loopback().cert_pem,
    );
    let this_binary = std::env::current_exe().expect("the path of the test binary");
    let endpoint = endpoint_at(address).as_str().to_owned();

    let child = tokio::task::spawn_blocking(move || {
        std::process::Command::new(this_binary)
            .args([
                "the_child_that_sees_a_system_trusting_the_endpoint",
                "--nocapture",
            ])
            .env(CHILD_ENDPOINT, endpoint)
            .env(CHILD_AUTHORITY, authority)
            .env(CHILD_SYSTEM_ROOTS, system_roots)
            .output()
    })
    .await
    .expect("the child ran")
    .expect("the child started");

    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(child.status.success(), "{report}");
    assert!(
        report.contains("1 passed"),
        "the child did not run: {report}"
    );
    assert_eq!(
        secrets.load(Ordering::SeqCst),
        0,
        "the secret reached an endpoint only the system trusted"
    );
}
