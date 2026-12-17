//! The UI of a node of a cluster in Firefox, behind TLS: a person signs in through the fake issuer, the session
//! cookie is the `__Host-` one and the browser keeps it over https, and the pages that differ by role are
//! photographed in both themes for each role.
//!
//! The control port serves plain http, as behind an ingress; a TLS relay of this scenario stands in front of it
//! and is the address of `control.public_url`. Run with `--test-threads 1`, as `m7_ui` does.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_e2e::browser::Browser;
use ostrel_e2e::dev_node::DevNode;
use ostrel_e2e::node_config::signing_keys;
use ostrel_testkit::oidc::{FakeOidcIssuer, OidcClient};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

use crate::m7_ui::{WAIT, screens};
use crate::support::{Test, node_binary};

const CLIENT_ID: &str = "ostrel-ui";
const CLIENT_SECRET: &str = "ui-secret";
const COOKIE_KEY: &str = "0123456789abcdef0123456789abcdef";
const SESSION_COOKIE: &str = "__Host-ostrel_session";

/// A TLS relay in front of the control port: what an ingress does.
struct TlsFront {
    port: u16,
    listener: Option<TcpListener>,
    task: Option<JoinHandle<()>>,
}

impl TlsFront {
    async fn bind() -> Result<Self, Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        Ok(Self {
            port: listener.local_addr()?.port(),
            listener: Some(listener),
            task: None,
        })
    }

    /// Starts relaying to the control port `upstream`.
    fn relay_to(&mut self, upstream: u16) -> Result<(), Box<dyn std::error::Error>> {
        let issued = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])?;
        let certificate = CertificateDer::from(issued.cert.der().to_vec());
        let key =
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(issued.signing_key.serialize_der()));
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)?;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = self.listener.take().ok_or("the relay already runs")?;
        self.task = Some(tokio::spawn(async move {
            while let Ok((client, _peer)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut client) = acceptor.accept(client).await else {
                        return;
                    };
                    let Ok(mut node) = TcpStream::connect(("127.0.0.1", upstream)).await else {
                        return;
                    };
                    let relayed = tokio::io::copy_bidirectional(&mut client, &mut node).await;
                    drop(relayed);
                });
            }
        }));
        Ok(())
    }
}

impl Drop for TlsFront {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

fn config(front: u16, issuer: &str) -> String {
    format!(
        "\
cluster:
  name: roles
backend:
  kind: memory
listeners:
  - name: dev
    kind: grpc
    bind: 127.0.0.1:0
control:
  bind: 127.0.0.1:0
  public_url: https://127.0.0.1:{front}
  ui:
    enabled: true
  session:
    cookie_key_env: OSTREL_COOKIE_KEY
ops:
  bind: 127.0.0.1:0
auth:
  client:
    issuer: https://ostrel.e2e.invalid
    signing_keys_env: OSTREL_SIGNING_KEYS
  control:
    issuers:
      - name: corp
        issuer: {issuer}
        audiences: [{CLIENT_ID}]
        attributes:
          subject: claims.sub
          email: claims.email
          groups: claims.groups
    roles:
      viewer: \"has(control.email)\"
      operator: \"'ostrel-operators' in control.groups\"
      admin: \"'ostrel-admins' in control.groups\"
    ui:
      issuer: corp
      client_id: {CLIENT_ID}
      client_secret_env: OSTREL_UI_SECRET
"
    )
}

struct Rig {
    issuer: FakeOidcIssuer,
    _node: DevNode,
    _front: TlsFront,
    browser: Browser,
    base: String,
}

async fn rig() -> Result<Rig, Box<dyn std::error::Error>> {
    let mut front = TlsFront::bind().await?;
    let base = format!("https://127.0.0.1:{}", front.port);
    let issuer = FakeOidcIssuer::start(
        OidcClient {
            client_id: CLIENT_ID.to_owned(),
            client_secret: Some(CLIENT_SECRET.to_owned()),
            redirect_uri: format!("{base}/ui/auth/callback"),
        },
        SystemTime::now(),
    )
    .await;
    let node = DevNode::serve(
        &node_binary(),
        config(front.port, &issuer.issuer()),
        vec![
            ("OSTREL_COOKIE_KEY".to_owned(), COOKIE_KEY.to_owned()),
            ("OSTREL_UI_SECRET".to_owned(), CLIENT_SECRET.to_owned()),
            ("OSTREL_SIGNING_KEYS".to_owned(), signing_keys()),
        ],
    )
    .await?;
    front.relay_to(node.control_port())?;
    let browser = Browser::start_accepting_insecure_certs().await?;
    Ok(Rig {
        issuer,
        _node: node,
        _front: front,
        browser,
        base,
    })
}

fn person(role: &str) -> Value {
    match role {
        "admin" => {
            json!({"sub": "root", "email": "root@acme.example", "groups": ["ostrel-admins", "ostrel-operators"]})
        }
        "operator" => {
            json!({"sub": "olga", "email": "olga@acme.example", "groups": ["ostrel-operators"]})
        }
        _viewer => json!({"sub": "ann", "email": "ann@acme.example", "groups": []}),
    }
}

impl Rig {
    /// Leaves the browser and signs `role` in through the issuer, ending on the overview.
    async fn sign_in_as(&self, role: &str) -> Result<(), Box<dyn std::error::Error>> {
        self.issuer.sign_in_as(&person(role));
        self.browser.forget_cookies().await?;
        self.browser.goto(&format!("{}/ui/", self.base)).await?;
        self.browser
            .until_true(
                "the sign-in page",
                WAIT,
                "return !!document.querySelector('a.btn-primary[href*=\"/ui/auth/login\"]');",
            )
            .await?;
        self.browser.click("a.btn-primary").await?;
        self.browser
            .until_true(
                "the overview",
                WAIT,
                "return location.pathname === '/ui/' && !!document.querySelector('main#main h1');",
            )
            .await?;
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_cookie_of_a_node_behind_tls_is_the_host_cookie_and_the_browser_keeps_it()
-> Test {
    let rig = rig().await?;

    rig.sign_in_as("operator").await?;

    let cookies = rig.browser.cookies().await?;
    let session = cookies
        .iter()
        .find(|cookie| cookie["name"] == SESSION_COOKIE)
        .unwrap_or_else(|| panic!("the browser keeps {SESSION_COOKIE}: {cookies:?}"));
    assert_eq!(session["secure"], true);
    assert_eq!(session["httpOnly"], true);
    assert_eq!(session["path"], "/");
    assert_eq!(session["sameSite"], "Lax");
    assert_eq!(
        rig.browser
            .run("return document.cookie;", Vec::new())
            .await?,
        "",
        "a script cannot read the session cookie"
    );
    rig.browser.goto(&format!("{}/ui/calls", rig.base)).await?;
    rig.browser
        .until_true(
            "the calls page signed in",
            WAIT,
            "return location.pathname === '/ui/calls' && !!document.querySelector('main#main h1');",
        )
        .await?;
    let shown = rig.browser.text(".user-btn").await?.unwrap_or_default();
    assert!(shown.contains("olga"), "{shown}");
    assert_eq!(rig.browser.problems().await?, Vec::<String>::new());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pages_that_differ_by_role_are_photographed_for_each_role_in_both_themes() -> Test {
    let rig = rig().await?;
    let pages = [
        ("overview", "/ui/"),
        ("calls", "/ui/calls"),
        ("contracts", "/ui/contracts"),
        ("dedup", "/ui/dedup"),
        ("clients", "/ui/clients"),
        ("nodes", "/ui/nodes"),
        ("config", "/ui/config"),
        ("audit", "/ui/audit"),
    ];
    let denied = |role: &str, page: &str| match (role, page) {
        ("viewer", "dedup") | ("viewer" | "operator", "config" | "audit") => 1,
        _allowed => 0,
    };
    for role in ["viewer", "operator", "admin"] {
        rig.sign_in_as(role).await?;
        for (name, path) in pages {
            rig.browser.goto(&format!("{}{path}", rig.base)).await?;
            rig.browser
                .until_true(
                    "the page",
                    WAIT,
                    "return !!document.querySelector('main#main h1');",
                )
                .await?;
            for (theme, dark) in [("light", false), ("dark", true)] {
                rig.browser.theme(dark).await?;
                rig.browser
                    .screenshot(&screens().join(role).join(theme).join(format!("{name}.png")))
                    .await?;
            }
            assert_eq!(
                rig.browser.count(".problem-forbidden").await?,
                denied(role, name),
                "{role} on {name}"
            );
            assert_eq!(
                rig.browser.problems().await?,
                Vec::<String>::new(),
                "{role} on {name}"
            );
        }
    }
    Ok(())
}
