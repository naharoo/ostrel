//! The seventh milestone, end to end: a cluster that keeps what its callers send out of its Backend, and the
//! faces an operator reads it through. A call with payload encryption on leaves no plaintext in Redis, an admin
//! reveals one payload and the audit log says so, an agent lists calls over MCP, a client signs in with
//! `private_key_jwt`, and the login page of the UI is served.
//!
//! Run it with `just demo`, which runs it after the sixth milestone's demo. It starts a Redis container and a node
//! whose op policy encrypts payloads with a `static` key provider; a Responder process serves `Invoices/Issue`
//! (marked `inspectable`) in the group `warehouse`. Then:
//!
//! 1. a call the Responder holds is in Redis, and a scan of every key and value of the keyspace finds its call
//!    id and no byte of its request; a second call is answered, and the scan finds none of its request or its
//!    result, though the Responder was handed the request intact and the caller the result intact;
//! 2. an admin reveals the request of the held call and the result of the answered one through the Admin API (the
//!    request of a call that has ended is no longer kept), and the audit log holds one `payload.viewed` record
//!    for each, naming the admin's subject, the call and the part;
//! 3. an MCP client asks `list_calls` and is told the held call; its tools hold no payload read, no contract push
//!    and no cancel;
//! 4. a client whose only credential is a private key authenticates with `private_key_jwt` and its call is
//!    answered, and the assertion it sent, sent again, is refused `invalid_client`;
//! 5. a node that serves the UI answers an unauthenticated visit with the login page.
//!
//! Every step asserts what it prints and ends the demo with a non-zero exit when it differs.
//!
//! What the demo does not show runs by itself: the keys of a KMS, a rotation of the master key and the sign-in of
//! a person in a browser are the scenarios of `m7_acceptance`, `m7_ui` and `m7_roles` in `just e2e`.

use std::error::Error;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use ostrel_contract_fixtures::billing_contract::{self, Invoices};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ADMIN_SUBJECT, ClientSpec, ConfigOptions, client_key_pair};
use ostrel_e2e::dev_node::DevNode;
use ostrel_e2e::http_client::at;
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET_HASH, Extra, signing_keys};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_sdk::{
    Attachment, Call, CallHandle, CallTimeout, Client, ClientId, Completion, Config, Credentials,
    Endpoint, PrivateKey,
};
use ostrel_testkit::oidc::{FakeOidcIssuer, OidcClient};
use prost::Message as _;
use serde_json::{Value, json};

const BILLING_PACKAGE: &str = "acme.billing.v1";
const GROUP: &str = "warehouse";
const SIGNER: &str = "demo-signer";
const KEYS: &str = r#"{"keys":[{"id":"pk-1","status":"active","key":"BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="}]}"#;
const UI_CLIENT_ID: &str = "ostrel-ui";
const UI_CLIENT_SECRET: &str = "ui-secret";
const COOKIE_KEY: &str = "0123456789abcdef0123456789abcdef";
const LONG_CALL: Duration = Duration::from_hours(1);

type Failure = Box<dyn Error>;

#[tokio::main]
async fn main() -> Result<(), Failure> {
    say("starting Redis, a token relay and a node whose op policy encrypts payloads");
    let tokens = Proxy::start(Vec::new()).await?;
    let (private_key, public_key) = client_key_pair();
    let keys = key_file()?;
    let cluster = started_cluster(&tokens, &keys, public_key).await?;
    std::fs::remove_file(&keys)?;
    tokens.point_at(vec![cluster.data_address(0)]);
    let caller = cluster.client(0).await?;
    let responder = cluster.responder(0, GROUP, 4)?;
    responder.until_ready(GRACE).await?;
    cluster.until_serving(&caller).await?;
    say(&format!(
        "a Responder of {} serves in the group `{GROUP}`",
        Invoices::ISSUE
    ));

    let held = redis_holds_no_plaintext(&cluster, &caller, &responder).await?;
    an_admin_reveals_and_the_audit_log_says_so(&cluster, &held).await?;
    mcp_lists_the_held_call(&cluster, &held.held_id).await?;
    a_private_key_jwt_client(&cluster, &tokens, &private_key).await?;
    the_login_page_is_served().await?;
    say("done");
    Ok(())
}

fn key_file() -> Result<std::path::PathBuf, Failure> {
    let path =
        std::env::temp_dir().join(format!("ostrel-m7-demo-keys-{}.json", std::process::id()));
    std::fs::write(&path, KEYS)?;
    Ok(path)
}

async fn started_cluster(
    tokens: &Proxy,
    keys: &std::path::Path,
    public_key: Value,
) -> Result<Cluster, Failure> {
    let target = std::env::current_exe()?
        .parent()
        .and_then(std::path::Path::parent)
        .ok_or("the demo does not run from a target directory")?
        .to_path_buf();
    let binary = |name: &str| -> Result<String, Failure> {
        target
            .join(name)
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| "a path is not text".into())
    };
    let mut options = ClusterOptions::new(
        &binary("ostrel-e2e-node")?,
        &binary("ostrel-e2e-responder")?,
        1,
    );
    options.extra = Extra {
        options: ConfigOptions {
            clients: vec![
                ConfigOptions::default().clients.remove(0),
                ClientSpec::with_public_key(SIGNER, public_key),
            ],
            token_endpoint: Some(format!("{}/oauth2/token", tokens.endpoint())),
            ..ConfigOptions::default()
        },
        sections: vec![
            format!(
                "crypto:\n  payload_encryption:\n    provider: static\n    static:\n      keys_file: {}\n",
                keys.display()
            ),
            "defaults:\n  op_policy:\n    encrypt_payloads: true\n".to_owned(),
        ],
        ..Extra::default()
    };
    let cluster = Cluster::start(options).await?;
    for (package, descriptor_set) in [
        (
            ostrel_contract_fixtures::example_contract::PACKAGE,
            ostrel_contract_fixtures::example_contract::DESCRIPTOR_SET.to_vec(),
        ),
        (
            BILLING_PACKAGE,
            ostrel_e2e::descriptors::Contract::of(billing_contract::DESCRIPTOR_SET)?
                .with_op_options("Invoices", "Issue", |options| {
                    options.inspectable = Some(true);
                })?
                .descriptor_set,
        ),
    ] {
        let pushed = cluster.push_everywhere(0, package, &descriptor_set).await?;
        say(&format!(
            "pushed {package} through node 0: HTTP {}",
            pushed.status
        ));
        require(pushed.status == 200, "the contract was not accepted")?;
    }
    Ok(cluster)
}

/// What the first step leaves for the next: the answered call and the held call.
struct Calls {
    answered: Answered,
    held_id: String,
    held_order: String,
    _held: CallHandle,
}

struct Answered {
    id: String,
    order: String,
}

async fn redis_holds_no_plaintext(
    cluster: &Cluster,
    caller: &Client,
    responder: &ResponderProcess,
) -> Result<Calls, Failure> {
    say("1. a call with encryption on: its payload is at the Responder and absent from Redis");
    let held_order = Behaviour::Hang.order_id("card-4111-1111-1111-1111");
    let held = started(caller, &held_order).await?;
    let held_id = held.call_id().to_string();
    responder
        .event(
            "the handler starting",
            &format!("started {held_order}"),
            GRACE,
        )
        .await?;
    say(&format!(
        "  the Responder was handed the request of {held_id} in the clear: it reports `started {held_order}`"
    ));
    let while_held = cluster.redis.keyspace_dump().await?;
    let record = cluster.redis.call_dump(&held_id).await?;
    say(&format!(
        "  scanned every key and value of Redis: {} keys, {} bytes",
        cluster.redis.keys("*").await?.len(),
        while_held.len()
    ));
    say(&format!(
        "  the scan reads the record of the call: its id occurs {} times, the op name {} times",
        occurrences(&while_held, held_id.as_bytes()),
        occurrences(&while_held, Invoices::ISSUE.as_bytes()),
    ));
    say(&format!(
        "  what Redis holds of the call, as stored: {}",
        escaped(&record, 700)
    ));
    say(&format!(
        "  the request `{held_order}` occurs {} times in it",
        occurrences(&while_held, held_order.as_bytes())
    ));
    require(
        occurrences(&while_held, held_id.as_bytes()) > 0 && !record.is_empty(),
        "the scan did not read the record of the held call",
    )?;
    require(
        occurrences(&while_held, held_order.as_bytes()) == 0,
        "the request of the held call is in Redis in the clear",
    )?;

    let order = Behaviour::Answer.order_id("account-9876-5432");
    let call = started(caller, &order).await?;
    let id = call.call_id().to_string();
    let completion = bounded("the call's answer", GRACE, call.result()).await?;
    let Completion::Response(payload) = completion else {
        return Err(format!("the call was not answered: {completion:?}").into());
    };
    let number = billing_contract::pb::Invoice::decode(payload.as_slice())?.number;
    say(&format!(
        "  the caller was handed the invoice `{number}` in the clear"
    ));
    require(
        number == invoice_number(&order),
        "the caller's result differs",
    )?;
    let finished = cluster.redis.keyspace_dump().await?;
    let result = invoice_number(&order);
    say(&format!(
        "  after the answer, the request `{order}` occurs {} times and the result `{result}` {} times in Redis; the id of the call occurs {} times",
        occurrences(&finished, order.as_bytes()),
        occurrences(&finished, result.as_bytes()),
        occurrences(&finished, id.as_bytes()),
    ));
    require(
        occurrences(&finished, id.as_bytes()) > 0
            && occurrences(&finished, order.as_bytes()) == 0
            && occurrences(&finished, result.as_bytes()) == 0
            && occurrences(&finished, held_order.as_bytes()) == 0,
        "a payload of a call is in Redis in the clear",
    )?;
    Ok(Calls {
        answered: Answered { id, order },
        held_id,
        held_order,
        _held: held,
    })
}

async fn an_admin_reveals_and_the_audit_log_says_so(
    cluster: &Cluster,
    calls: &Calls,
) -> Result<(), Failure> {
    let answered = &calls.answered;
    say("2. an admin reveals payloads; the audit log has the records");
    let request = cluster
        .admin_get(0, &format!("/calls/{}/payload?part=request", calls.held_id))
        .await?;
    say(&format!(
        "  GET /calls/{}/payload?part=request (the call the Responder holds): HTTP {} {}",
        calls.held_id, request.status, request.body
    ));
    let result = cluster
        .admin_get(0, &format!("/calls/{}/payload?part=result", answered.id))
        .await?;
    say(&format!(
        "  GET /calls/{}/payload?part=result (the answered call): HTTP {} {}",
        answered.id, result.status, result.body
    ));
    require(
        request.status == 200
            && at(&request.body, "/payload/orderId") == &json!(calls.held_order)
            && result.status == 200
            && at(&result.body, "/payload/number") == &json!(invoice_number(&answered.order)),
        "the reveal did not show the payloads",
    )?;
    let records = until("the reveals in the audit log", GRACE, || async {
        let listing = cluster
            .admin_get(0, "/audit?action=payload.viewed")
            .await
            .ok()?;
        let records: Vec<Value> = listing.body.get("items")?.as_array()?.clone();
        (records.len() >= 2).then_some(records)
    })
    .await?;
    let mut seen = Vec::new();
    for record in &records {
        say(&format!(
            "  audit: {} of {} by {} on the surface {}: {}, part {}",
            text(record, "/action"),
            text(record, "/target"),
            text(record, "/actor/subject"),
            text(record, "/actor/surface"),
            text(record, "/outcome"),
            text(record, "/details/part"),
        ));
        require(
            text(record, "/actor/subject") == ADMIN_SUBJECT
                && text(record, "/outcome") == "accepted",
            "an audit record is not the admin's accepted reveal",
        )?;
        seen.push((
            text(record, "/target").to_owned(),
            text(record, "/details/part").to_owned(),
        ));
    }
    seen.sort();
    let mut wanted = vec![
        (calls.held_id.clone(), "request".to_owned()),
        (answered.id.clone(), "result".to_owned()),
    ];
    wanted.sort();
    require(
        seen == wanted,
        &format!("the audit log holds the reveals {seen:?}, not {wanted:?}"),
    )
}

async fn mcp_lists_the_held_call(cluster: &Cluster, held_id: &str) -> Result<(), Failure> {
    say("3. an MCP client lists the calls and is offered no payload, push or cancel tool");
    let url = format!("{}/mcp", cluster.node(0).control_url());
    let token = cluster.admin_token()?;
    let tools = mcp(&url, &token, "tools/list", json!({})).await?;
    let names: Vec<&str> = at(&tools, "/tools")
        .as_array()
        .ok_or("tools/list answered no tools")?
        .iter()
        .filter_map(|tool| at(tool, "/name").as_str())
        .collect();
    say(&format!(
        "  tools/list offers {} tools: {names:?}",
        names.len()
    ));
    require(
        names.contains(&"list_calls")
            && names.iter().all(|name| {
                !name.contains("payload") && !name.contains("push") && *name != "cancel_call"
            }),
        "the tools offered are not the read-only set",
    )?;
    let listed = mcp(
        &url,
        &token,
        "tools/call",
        json!({"name": "list_calls", "arguments": {"state": "NON_TERMINAL"}}),
    )
    .await?;
    let ids: Vec<&str> = at(&listed, "/structuredContent/items")
        .as_array()
        .ok_or("list_calls answered no items")?
        .iter()
        .filter_map(|item| at(item, "/callId").as_str())
        .collect();
    say(&format!(
        "  list_calls (NON_TERMINAL) lists {ids:?}; the held call is {held_id}"
    ));
    require(
        ids == [held_id],
        "list_calls does not list exactly the held call",
    )
}

/// The `result` of one stateless JSON-RPC call to the MCP endpoint.
async fn mcp(url: &str, token: &str, method: &str, params: Value) -> Result<Value, Failure> {
    let answer = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
        .timeout(GRACE)
        .send()
        .await?;
    require(
        answer.status().as_u16() == 200,
        &format!("MCP {method} answered HTTP {}", answer.status()),
    )?;
    let body: Value = answer.json().await?;
    body.get("result")
        .cloned()
        .ok_or_else(|| format!("MCP {method} answered {body}").into())
}

async fn a_private_key_jwt_client(
    cluster: &Cluster,
    tokens: &Proxy,
    private_key: &str,
) -> Result<(), Failure> {
    say("4. a client with a private key and no secret authenticates with private_key_jwt");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let capture = Arc::clone(&seen);
    tokens.observe(move |chunk| {
        capture
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(chunk);
    });
    let gateway: Endpoint = cluster.node(0).data_endpoint().parse()?;
    let token_endpoint: Endpoint = tokens.endpoint().parse()?;
    let signer = Client::connect(
        &Config::new(
            gateway,
            Credentials::PrivateKeyJwt {
                client_id: SIGNER.parse::<ClientId>()?,
                key: PrivateKey::from_jwk(private_key)?,
            },
        )
        .with_token_endpoint(token_endpoint.serving_tokens()),
    )
    .await?;
    let order = Behaviour::Answer.order_id("signed");
    let completion = bounded("the signer's answer", GRACE, async {
        let call = started(&signer, &order).await?;
        Ok::<_, Failure>(call.result().await)
    })
    .await??;
    let Completion::Response(payload) = completion else {
        return Err(format!("the call was not answered: {completion:?}").into());
    };
    let number = billing_contract::pb::Invoice::decode(payload.as_slice())?.number;
    say(&format!("  {SIGNER} was answered `{number}`"));
    require(
        number == invoice_number(&order),
        "the signer's result differs",
    )?;

    let form = first_form_of(&seen.lock().unwrap_or_else(PoisonError::into_inner))?;
    let form = String::from_utf8(form)?;
    say(&format!(
        "  the token request carried {}",
        form.split('&')
            .map(|pair| pair.split('=').next().unwrap_or_default())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    require(
        form.contains("client_assertion=") && !form.contains("client_secret="),
        "the token request is not a private_key_jwt assertion",
    )?;
    let replay = reqwest::Client::new()
        .post(format!("{}/oauth2/token", cluster.node(0).data_endpoint()))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form)
        .timeout(GRACE)
        .send()
        .await?;
    let status = replay.status().as_u16();
    let answer: Value = replay.json().await?;
    say(&format!(
        "  the same assertion sent again: HTTP {status} {answer}"
    ));
    require(
        (status, answer) == (401, json!({"error": "invalid_client"})),
        "the replayed assertion was not refused",
    )
}

/// The body of the first request the relay saw, which is the form the SDK sent the token endpoint.
fn first_form_of(seen: &[u8]) -> Result<Vec<u8>, Failure> {
    let separator = b"\r\n\r\n";
    let at = seen
        .windows(separator.len())
        .position(|window| window == separator)
        .ok_or("the relay saw no request with a body")?;
    Ok(seen
        .get(at + separator.len()..)
        .ok_or("the form is past the end of what was seen")?
        .to_vec())
}

async fn the_login_page_is_served() -> Result<(), Failure> {
    say("5. a node that serves the UI answers a visitor with the login page");
    let issuer = FakeOidcIssuer::start(
        OidcClient {
            client_id: UI_CLIENT_ID.to_owned(),
            client_secret: Some(UI_CLIENT_SECRET.to_owned()),
            redirect_uri: "https://ostrel.demo.invalid/ui/auth/callback".to_owned(),
        },
        SystemTime::now(),
    )
    .await;
    let binary = std::env::current_exe()?
        .parent()
        .and_then(std::path::Path::parent)
        .ok_or("the demo does not run from a target directory")?
        .join("ostrel-e2e-node");
    let node = DevNode::serve(
        &binary,
        ui_config(&issuer.issuer()),
        vec![
            ("OSTREL_COOKIE_KEY".to_owned(), COOKIE_KEY.to_owned()),
            ("OSTREL_UI_SECRET".to_owned(), UI_CLIENT_SECRET.to_owned()),
            ("OSTREL_SIGNING_KEYS".to_owned(), signing_keys()),
        ],
    )
    .await?;
    let page = reqwest::Client::new()
        .get(format!("{}/ui/", node.control_url()))
        .timeout(GRACE)
        .send()
        .await?;
    let status = page.status().as_u16();
    let address = page.url().path().to_owned();
    let kind = page
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = page.text().await?;
    let heading = body
        .split("<h1>")
        .nth(1)
        .and_then(|rest| rest.split("</h1>").next())
        .unwrap_or_default()
        .replace("<span class=\"mono\">", "")
        .replace("</span>", "");
    say(&format!(
        "  GET /ui/ without a session: HTTP {status} at {address}, {kind}, heading `{heading}`"
    ));
    require(
        status == 200
            && address == "/ui/signin"
            && kind.starts_with("text/html")
            && body.contains("Sign in with"),
        "the login page was not served",
    )
}

fn ui_config(issuer: &str) -> String {
    format!(
        "\
cluster:
  name: demo
backend:
  kind: memory
listeners:
  - name: dev
    kind: grpc
    bind: 127.0.0.1:0
    expose: [internal]
control:
  bind: 127.0.0.1:0
  public_url: https://ostrel.demo.invalid
  session:
    cookie_key_env: OSTREL_COOKIE_KEY
ops:
  bind: 127.0.0.1:0
auth:
  client:
    issuer: https://ostrel.e2e.invalid
    signing_keys_env: OSTREL_SIGNING_KEYS
    clients:
      - id: {CLIENT_ID}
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
    roles:
      viewer: \"has(control.subject)\"
    ui:
      issuer: corp
      client_id: {UI_CLIENT_ID}
      client_secret_env: OSTREL_UI_SECRET
"
    )
}

async fn started(caller: &Client, order_id: &str) -> Result<CallHandle, Failure> {
    let request = billing_contract::pb::IssueRequest {
        order_id: order_id.to_owned(),
    };
    let call = Call::of(Invoices::ISSUE.parse()?, request.encode_to_vec())
        .request_type("acme.billing.v1.IssueRequest".to_owned())
        .timeout(CallTimeout::try_from(LONG_CALL)?);
    match caller.start(call).await {
        Ok(Attachment::Running(handle)) => Ok(handle),
        Ok(Attachment::Ended(completion)) => {
            Err(format!("the call ended before it was accepted: {completion:?}").into())
        }
        Err(failure) => Err(format!("the call was not accepted: {failure:?}").into()),
    }
}

fn occurrences(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

/// The first `limit` bytes of `bytes` as text, where a byte that is not printable ASCII is `\xNN`.
fn escaped(bytes: &[u8], limit: usize) -> String {
    let mut shown = String::new();
    for byte in bytes.iter().take(limit) {
        if byte.is_ascii_graphic() || *byte == b' ' {
            shown.push(char::from(*byte));
        } else if write!(shown, "\\x{byte:02x}").is_err() {
            break;
        }
    }
    if bytes.len() > limit {
        shown.push_str("...");
    }
    shown
}

fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or("none")
}

fn require(holds: bool, otherwise: &str) -> Result<(), Failure> {
    if holds { Ok(()) } else { Err(otherwise.into()) }
}

#[expect(
    clippy::print_stdout,
    reason = "a demo tells what it does on the standard output"
)]
fn say(line: &str) {
    println!("{line}");
}
