//! Acceptance clause 6 of milestone M4: a listener with TLS serves the Rust SDK, and a connection past
//! `max_connections` is refused without disturbing the connections already open.
//!
//! Each runs on a node that also has the plaintext listener of every other scenario, so that what is shown of
//! the listener it hardens is shown beside one that is not.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, Extra};
use ostrel_e2e::raw_client::{RawClient, RawError};
use ostrel_e2e::wait::GRACE;
use ostrel_gateway_proto::ostrel::gateway::v1::GetCallRequest;
use ostrel_sdk::{
    Client as SdkClient, ClientId, ClientSecret, Completion, Config, Credentials, Endpoint,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tonic::Code;

use crate::support::{Test, issue_call};
use crate::user_support::{Users, cluster_of_users};

const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const FRAME_SETTINGS: u8 = 0x4;
const FRAME_PING: u8 = 0x6;
const FLAG_ACK: u8 = 0x1;
const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

/// A certificate for `127.0.0.1` and its key, written under a directory of this scenario's own.
struct Material {
    cert: PathBuf,
    key: PathBuf,
}

fn certificate() -> Result<Material, Box<dyn std::error::Error>> {
    let issued = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])?;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("tls-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir)?;
    let material = Material {
        cert: dir.join("cert.pem"),
        key: dir.join("key.pem"),
    };
    std::fs::write(&material.cert, issued.cert.pem())?;
    std::fs::write(&material.key, issued.signing_key.serialize_pem())?;
    Ok(material)
}

fn listener(name: &str, keys: &str) -> String {
    format!("  - name: {name}\n    kind: grpc\n    bind: 127.0.0.1:0\n{keys}")
}

/// The next HTTP/2 frame of `connection`: its type and flags, or `None` where the node ended it.
async fn next_frame_of(connection: &mut TcpStream) -> Option<(u8, u8)> {
    let mut header = [0_u8; 9];
    connection.read_exact(&mut header).await.ok()?;
    let length = u32::from_be_bytes([0, header[0], header[1], header[2]]);
    let mut payload = vec![0_u8; usize::try_from(length).ok()?];
    connection.read_exact(&mut payload).await.ok()?;
    Some((header[3], header[4]))
}

/// An HTTP/2 connection to `address` that has been told the node's settings, which says the node took it in.
async fn opened_and_taken_in(address: &str) -> Result<TcpStream, Box<dyn std::error::Error>> {
    let mut connection = TcpStream::connect(address).await?;
    connection.write_all(H2_PREFACE).await?;
    connection
        .write_all(&[0, 0, 0, FRAME_SETTINGS, 0, 0, 0, 0, 0])
        .await?;
    tokio::time::timeout(GRACE, async {
        loop {
            match next_frame_of(&mut connection).await {
                Some((FRAME_SETTINGS, flags)) if flags & FLAG_ACK == 0 => return Ok(()),
                Some(_other) => {}
                None => return Err("the node ended a connection it should have taken in"),
            }
        }
    })
    .await
    .map_err(|_elapsed| "the node never sent its settings")??;
    Ok(connection)
}

/// Everything the node sends to a client that opens an HTTP/2 connection to `address` in plaintext, until it
/// ends the connection. A node that closes the connection as it is accepted may reset it under the client's
/// own writes and reads, which ends the connection as an end does: what matters is what was sent before.
async fn sent_to_a_client_that_speaks_http2(
    address: &str,
) -> Result<(Vec<u8>, std::io::Result<usize>), Box<dyn std::error::Error>> {
    let mut connection = TcpStream::connect(address).await?;
    let _written = connection.write_all(H2_PREFACE).await;
    let _written = connection
        .write_all(&[0, 0, 0, FRAME_SETTINGS, 0, 0, 0, 0, 0])
        .await;
    let mut sent = Vec::new();
    let ended = tokio::time::timeout(GRACE, connection.read_to_end(&mut sent))
        .await
        .map_err(|_elapsed| "the node never ended the connection")?;
    Ok((sent, ended))
}

fn address_of(endpoint: &str) -> String {
    endpoint
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listener_with_tls_serves_the_rust_sdk_and_gives_a_plaintext_client_nothing_beside_a_plaintext_listener()
-> Test {
    let idp = Issuer::start().await?;
    let material = certificate()?;
    let cluster = cluster_of_users(Users {
        require_client_auth: true,
        extra: Extra {
            more_listeners: vec![listener(
                "secure",
                &format!(
                    "    tls:\n      cert_file: {}\n      key_file: {}\n",
                    material.cert.display(),
                    material.key.display()
                ),
            )],
            ..Extra::default()
        },
        ..Users::of(&idp)
    })
    .await?;
    let secure = cluster
        .node(0)
        .listener_endpoint("secure", "https")
        .ok_or("the node did not say which port it took for `secure`")?;
    let responder = cluster.responder(0, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let config = Config::new(
        secure.parse::<Endpoint>()?,
        Credentials::ClientSecret {
            client_id: CLIENT_ID.parse::<ClientId>()?,
            secret: ClientSecret::try_from(CLIENT_SECRET.to_owned())?,
        },
    )
    .with_certificate_authority(material.cert.clone());
    let over_tls = SdkClient::connect(&config).await?;
    let on_plaintext = cluster.client(0).await?;

    let secured = over_tls.call(issue_call("o-1", CALL_TIMEOUT)?).await;
    let plain = on_plaintext.call(issue_call("o-2", CALL_TIMEOUT)?).await;
    let (sent, _ended) = sent_to_a_client_that_speaks_http2(&address_of(&secure)).await?;

    assert!(
        matches!(secured, Completion::Response(_)),
        "over TLS: {secured:?}"
    );
    assert!(
        matches!(plain, Completion::Response(_)),
        "on the plaintext listener: {plain:?}"
    );
    assert_ne!(
        sent.get(3),
        Some(&FRAME_SETTINGS),
        "a plaintext client was answered in HTTP/2 by a listener with TLS"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_past_max_connections_is_refused_and_the_connections_already_open_keep_serving()
-> Test {
    let idp = Issuer::start().await?;
    let cluster = cluster_of_users(Users {
        require_client_auth: true,
        extra: Extra {
            more_listeners: vec![listener("limited", "    max_connections: 2\n")],
            ..Extra::default()
        },
        ..Users::of(&idp)
    })
    .await?;
    let limited = cluster
        .node(0)
        .listener_endpoint("limited", "http")
        .ok_or("the node did not say which port it took for `limited`")?;
    let granted = cluster.raw_client(0).await?;
    let first = RawClient::with_token(&limited, granted.token())?;
    let unknown = || GetCallRequest {
        call_id: ostrel_gateway_proto::identifiers::CallId::generate().to_string(),
        ..GetCallRequest::default()
    };
    let before = first.get_call(unknown()).await;
    let mut filler = opened_and_taken_in(&address_of(&limited)).await?;

    let (sent, _ended) = sent_to_a_client_that_speaks_http2(&address_of(&limited)).await?;
    let after = first.get_call(unknown()).await;
    filler
        .write_all(&[0, 0, 8, FRAME_PING, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8])
        .await?;
    let answered = tokio::time::timeout(GRACE, async {
        loop {
            match next_frame_of(&mut filler).await {
                Some((FRAME_PING, flags)) if flags & FLAG_ACK != 0 => return true,
                Some(_other) => {}
                None => return false,
            }
        }
    })
    .await
    .map_err(|_elapsed| "the open connection never answered a ping")?;

    assert!(
        matches!(&before, Err(RawError::Status(status)) if status.code() == Code::NotFound),
        "{before:?}"
    );
    assert!(
        sent.is_empty(),
        "the node answered a connection past its limit with {} bytes",
        sent.len()
    );
    assert!(
        matches!(&after, Err(RawError::Status(status)) if status.code() == Code::NotFound),
        "the connection open before is served after: {after:?}"
    );
    assert!(answered, "the connection that was taken in is still served");
    Ok(())
}
