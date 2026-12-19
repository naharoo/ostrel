//! A node of a cluster that serves the UI, the fake issuer people sign in through, a TLS relay in front of its
//! control port as an ingress is, and a Firefox that accepts the relay's certificate: what the scenarios of the UI
//! in Firefox share.
//!
//! The control port serves plain http; the relay is the address of `control.public_url`. The scenarios take the
//! browser's ports one at a time: run them with `--test-threads 1`.

use std::sync::Arc;
use std::time::SystemTime;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD};
use ostrel_e2e::browser::Browser;
use ostrel_e2e::dev_node::DevNode;
use ostrel_e2e::node_config::{
    CLIENT_ID as CALLER_ID, CLIENT_SECRET, CLIENT_SECRET_HASH, signing_keys,
};
use ostrel_testkit::oidc::{FakeOidcIssuer, OidcClient, percent_encode, query_of};
use ring::digest::{SHA256, digest};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

use crate::m7_ui::WAIT;
use crate::support::node_binary;

pub(crate) type Failure = Box<dyn std::error::Error>;

pub(crate) const UI_CLIENT_ID: &str = "ostrel-ui";
const UI_CLIENT_SECRET: &str = "ui-secret";
const COOKIE_KEY: &str = "0123456789abcdef0123456789abcdef";
pub(crate) const SESSION_COOKIE: &str = "__Host-ostrel_session";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

/// A TLS relay in front of the control port: what an ingress does.
pub(crate) struct TlsFront {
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

fn config(front: u16, issuer: &str, sections: &str) -> String {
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
    expose: [internal]
control:
  bind: 127.0.0.1:0
  public_url: https://127.0.0.1:{front}
  session:
    cookie_key_env: OSTREL_COOKIE_KEY
ops:
  bind: 127.0.0.1:0
housekeeping:
  contracts_poll_interval: 250ms
auth:
  client:
    issuer: https://ostrel.e2e.invalid
    signing_keys_env: OSTREL_SIGNING_KEYS
    clients:
      - id: {CALLER_ID}
        methods:
          client_secret:
            hash: '{CLIENT_SECRET_HASH}'
  authz:
    default_call: 'true'
    default_serve: 'true'
  control:
    issuers:
      - name: corp
        issuer: {issuer}
        audiences: [{UI_CLIENT_ID}]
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
      client_id: {UI_CLIENT_ID}
      client_secret_env: OSTREL_UI_SECRET
{sections}"
    )
}

/// What the scenarios of the UI in Firefox share: a node, an issuer, an ingress and a browser.
pub(crate) struct Rig {
    pub(crate) issuer: FakeOidcIssuer,
    pub(crate) node: DevNode,
    _front: TlsFront,
    pub(crate) browser: Browser,
    pub(crate) base: String,
}

pub(crate) fn person(role: &str) -> Value {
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
    /// A node that serves the UI and the Admin API, with `sections` more top-level sections in its config.
    pub(crate) async fn start(sections: &str) -> Result<Self, Failure> {
        let mut front = TlsFront::bind().await?;
        let base = format!("https://127.0.0.1:{}", front.port);
        let issuer = FakeOidcIssuer::start(
            OidcClient {
                client_id: UI_CLIENT_ID.to_owned(),
                client_secret: Some(UI_CLIENT_SECRET.to_owned()),
                redirect_uri: format!("{base}/ui/auth/callback"),
            },
            SystemTime::now(),
        )
        .await;
        let node = DevNode::serve(
            &node_binary(),
            config(front.port, &issuer.issuer(), sections),
            vec![
                ("OSTREL_COOKIE_KEY".to_owned(), COOKIE_KEY.to_owned()),
                ("OSTREL_UI_SECRET".to_owned(), UI_CLIENT_SECRET.to_owned()),
                ("OSTREL_SIGNING_KEYS".to_owned(), signing_keys()),
            ],
        )
        .await?;
        front.relay_to(node.control_port())?;
        let browser = Browser::start_accepting_insecure_certs().await?;
        Ok(Self {
            issuer,
            node,
            _front: front,
            browser,
            base,
        })
    }

    pub(crate) fn data_endpoint(&self) -> String {
        self.node.data_endpoint()
    }

    /// Leaves the browser and signs `role` in through the issuer, ending on the overview.
    pub(crate) async fn sign_in_as(&self, role: &str) -> Result<(), Failure> {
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

    /// An ID token the issuer gives `role`, which the control port takes as a bearer token: the authorization
    /// code flow made without a browser.
    pub(crate) async fn bearer(&self, role: &str) -> Result<String, Failure> {
        self.issuer.sign_in_as(&person(role));
        let redirect = format!("{}/ui/auth/callback", self.base);
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, VERIFIER.as_bytes()));
        let url = format!(
            "{}/authorize?response_type=code&client_id={UI_CLIENT_ID}&redirect_uri={}&scope=openid&state=s&nonce=n&code_challenge={challenge}&code_challenge_method=S256",
            self.issuer.issuer(),
            percent_encode(&redirect)
        );
        let back = self.issuer.sign_in(&url);
        let code = query_of(&back)
            .remove("code")
            .ok_or_else(|| format!("the issuer sent no code: {back}"))?;
        let answer: Value = reqwest::Client::new()
            .post(format!("{}/token", self.issuer.issuer()))
            .basic_auth(UI_CLIENT_ID, Some(UI_CLIENT_SECRET))
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", redirect.as_str()),
                ("code_verifier", VERIFIER),
            ])
            .send()
            .await?
            .json()
            .await?;
        Ok(answer
            .get("id_token")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("the issuer gave no ID token: {answer}"))?
            .to_owned())
    }

    /// Pushes a contract as an admin and gives the status of the answer.
    pub(crate) async fn push(&self, package: &str, descriptor_set: &[u8]) -> Result<u16, Failure> {
        let bearer = self.bearer("admin").await?;
        let answer = reqwest::Client::new()
            .post(format!("{}/api/v1/contracts:push", self.node.control_url()))
            .bearer_auth(bearer)
            .json(&json!({
                "package": package,
                "descriptor_set": BASE64.encode(descriptor_set),
                "force": false,
            }))
            .send()
            .await?;
        Ok(answer.status().as_u16())
    }

    /// A responder of `group` that serves the billing and orders contracts, and the broadcast contract where
    /// `broadcast` says so, and waits until the node holds its registrations.
    pub(crate) async fn responder(
        &self,
        group: &str,
        broadcast: bool,
        feed: bool,
    ) -> Result<ostrel_e2e::responder_process::ResponderProcess, Failure> {
        let responder = ostrel_e2e::responder_process::ResponderProcess::start(
            &crate::support::responder_binary(),
            &ostrel_e2e::responder_args::ResponderArgs {
                endpoint: self.data_endpoint(),
                client_id: CALLER_ID.to_owned(),
                secret: CLIENT_SECRET.to_owned(),
                group: group.to_owned(),
                capacity: 4,
                drain_timeout_ms: 3_000,
                shipping: false,
                broadcast,
                notices: false,
                feed,
                token_endpoint: None,
                clock_ahead_ms: 0,
                second_group: None,
                group_label_key: None,
                instance_label: None,
            },
        )?;
        responder.until_ready(ostrel_e2e::wait::GRACE).await?;
        Ok(responder)
    }

    /// Pushes what the warehouse responder serves: `billing` (as the scenario shapes it) and the orders contract.
    pub(crate) async fn push_what_the_warehouse_serves(
        &self,
        billing: &[u8],
    ) -> Result<(), Failure> {
        self.push_all(&[
            (crate::support::BILLING_PACKAGE, billing),
            (
                ostrel_contract_fixtures::example_contract::PACKAGE,
                ostrel_contract_fixtures::example_contract::DESCRIPTOR_SET,
            ),
        ])
        .await
    }

    /// Pushes each contract and waits until the node lists the ops of each.
    pub(crate) async fn push_all(&self, contracts: &[(&str, &[u8])]) -> Result<(), Failure> {
        for (package, set) in contracts.iter().copied() {
            let status = self.push(package, set).await?;
            if status != 200 {
                return Err(format!("pushing {package} answered {status}").into());
            }
        }
        let bearer = self.bearer("viewer").await?;
        let url = format!("{}/api/v1/ops?limit=500", self.node.control_url());
        ostrel_e2e::wait::until(
            "the node serving both contracts",
            ostrel_e2e::wait::GRACE * 3,
            || async {
                let answer: Value = reqwest::Client::new()
                    .get(&url)
                    .bearer_auth(&bearer)
                    .send()
                    .await
                    .ok()?
                    .json()
                    .await
                    .ok()?;
                let ops = answer.get("items")?.as_array()?;
                let serves = |package: &str| {
                    ops.iter().any(|op| {
                        op["op"]
                            .as_str()
                            .is_some_and(|name| name.starts_with(package))
                    })
                };
                contracts
                    .iter()
                    .all(|(package, _set)| serves(package))
                    .then_some(())
            },
        )
        .await?;
        Ok(())
    }

    /// The audit records of `action`, once the node has written at least `count` of them: the audit log is written
    /// asynchronously, so a read made at once may not hold what has just been done.
    pub(crate) async fn audit_records(
        &self,
        action: &str,
        count: usize,
    ) -> Result<Vec<Value>, Failure> {
        let bearer = self.bearer("admin").await?;
        let url = format!("{}/api/v1/audit?action={action}", self.node.control_url());
        let records =
            ostrel_e2e::wait::until("the audit records", ostrel_e2e::wait::GRACE, || async {
                let answer: Value = reqwest::Client::new()
                    .get(&url)
                    .bearer_auth(&bearer)
                    .send()
                    .await
                    .ok()?
                    .json()
                    .await
                    .ok()?;
                let items = answer.get("items")?.as_array()?.clone();
                (items.len() >= count).then_some(items)
            })
            .await?;
        Ok(records)
    }

    /// Waits until the node lists an op named `op`.
    pub(crate) async fn until_op_listed(&self, op: &str) -> Result<(), Failure> {
        let bearer = self.bearer("viewer").await?;
        let url = format!("{}/api/v1/ops?limit=500", self.node.control_url());
        ostrel_e2e::wait::until(
            "the node serving the op",
            ostrel_e2e::wait::GRACE * 3,
            || async {
                let answer: Value = reqwest::Client::new()
                    .get(&url)
                    .bearer_auth(&bearer)
                    .send()
                    .await
                    .ok()?
                    .json()
                    .await
                    .ok()?;
                answer
                    .get("items")?
                    .as_array()?
                    .iter()
                    .any(|listed| listed["op"].as_str().is_some_and(|name| name.ends_with(op)))
                    .then_some(())
            },
        )
        .await?;
        Ok(())
    }

    /// The SDK client of the node's one registered caller.
    pub(crate) async fn caller(&self) -> Result<ostrel_sdk::Client, Failure> {
        let endpoint: ostrel_sdk::Endpoint = self.data_endpoint().parse()?;
        Ok(ostrel_sdk::Client::connect(&ostrel_sdk::Config::new(
            endpoint,
            ostrel_sdk::Credentials::ClientSecret {
                client_id: CALLER_ID.parse::<ostrel_sdk::ClientId>()?,
                secret: ostrel_sdk::ClientSecret::try_from(CLIENT_SECRET.to_owned())?,
            },
        ))
        .await?)
    }
}

/// A node with what every page has something to show of: two contracts with a second revision of one, a Responder
/// in a group, a call that completed and a call a Responder holds.
pub(crate) struct Populated {
    pub(crate) rig: Rig,
    _responder: ostrel_e2e::responder_process::ResponderProcess,
    _caller: ostrel_sdk::Client,
    _holding: ostrel_sdk::CallHandle,
    pub(crate) running: String,
    pub(crate) done: String,
}

pub(crate) const PACKAGE: &str = crate::support::BILLING_PACKAGE;
pub(crate) const OP: &str = "acme.billing.v1.Invoices/Issue";

impl Populated {
    pub(crate) async fn start() -> Result<Self, Failure> {
        use ostrel_e2e::warehouse::Behaviour;
        let rig = Rig::start("").await?;
        rig.push_what_the_warehouse_serves(
            ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET,
        )
        .await?;
        let responder = rig.responder("warehouse", false, false).await?;
        let caller = rig.caller().await?;
        let finished = crate::support::accepted(
            &caller,
            crate::support::issue_call(
                &Behaviour::Answer.order_id("answered"),
                std::time::Duration::from_secs(50),
            )?,
        )
        .await?;
        let done = finished.call_id().to_string();
        tokio::time::timeout(ostrel_e2e::wait::GRACE * 3, finished.result())
            .await
            .map_err(|_elapsed| "the first call of the populated node did not finish in time")?;
        let order = Behaviour::Hang.order_id("held");
        let holding = crate::support::accepted(
            &caller,
            crate::support::issue_call(&order, std::time::Duration::from_secs(55))?,
        )
        .await?;
        responder
            .event(
                "the call starting",
                &format!("started {order}"),
                ostrel_e2e::wait::GRACE,
            )
            .await?;
        let second = ostrel_e2e::descriptors::Contract::of(
            ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET,
        )?
        .with_rpc("Invoices", "Void")?;
        let pushed = rig.push(PACKAGE, &second.descriptor_set).await?;
        if pushed != 200 {
            return Err(format!("the second revision answered {pushed}").into());
        }
        rig.until_op_listed("Invoices/Void").await?;
        Ok(Self {
            running: holding.call_id().to_string(),
            done,
            _holding: holding,
            _caller: caller,
            _responder: responder,
            rig,
        })
    }

    /// Each page of the UI with the reference file it is built after, the path it has here, and whether it
    /// differs by role.
    pub(crate) fn pages(&self) -> Vec<Page> {
        let op = OP.replace('/', "%2F");
        let page =
            |name: &'static str, reference: &'static str, path: String, by_role: bool| Page {
                name,
                reference,
                path,
                by_role,
            };
        vec![
            page("overview", "index.html", "/ui/".to_owned(), false),
            page("calls", "calls.html", "/ui/calls".to_owned(), true),
            page(
                "calls-empty",
                "calls-empty.html",
                "/ui/calls?tenant=nobody".to_owned(),
                false,
            ),
            page(
                "call-running",
                "call.html",
                format!("/ui/calls/{}", self.running),
                true,
            ),
            page(
                "call-done",
                "call-done.html",
                format!("/ui/calls/{}", self.done),
                true,
            ),
            page("ops", "ops.html", "/ui/ops".to_owned(), false),
            page("op", "op.html", format!("/ui/ops/{op}"), false),
            page(
                "registrations",
                "registrations.html",
                "/ui/registrations".to_owned(),
                true,
            ),
            page(
                "contracts",
                "contracts.html",
                "/ui/contracts".to_owned(),
                false,
            ),
            page(
                "contract",
                "contract.html",
                format!("/ui/contracts/{PACKAGE}"),
                true,
            ),
            page(
                "contract-diff",
                "contract-diff.html",
                format!("/ui/contracts/{PACKAGE}/diff?from=1&to=2"),
                false,
            ),
            page(
                "contract-check",
                "contract-check.html",
                "/ui/contracts/check".to_owned(),
                false,
            ),
            page("dedup", "dedup.html", "/ui/dedup".to_owned(), true),
            page("clients", "clients.html", "/ui/clients".to_owned(), false),
            page("nodes", "nodes.html", "/ui/nodes".to_owned(), true),
            page("config", "config.html", "/ui/config".to_owned(), true),
            page("audit", "audit.html", "/ui/audit".to_owned(), true),
        ]
    }
}

/// A page of the UI beside the reference page it is built after.
pub(crate) struct Page {
    pub(crate) name: &'static str,
    pub(crate) reference: &'static str,
    pub(crate) path: String,
    pub(crate) by_role: bool,
}
