//! `ostrel ctl login` by the authorization code flow with PKCE, against a real node and an issuer that has no
//! device grant, and then a read the cached login is good for.

use ostrel_e2e::dev_node::DevNode;
use ostrel_e2e::node_config::signing_keys;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_testkit::oidc::{FakeOidcIssuer, OidcClient};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::Command;

use crate::support::{Test, node_binary};

const CLI_CLIENT: &str = "ostrel-cli";

fn config(issuer: &str) -> String {
    format!(
        "\
cluster:
  name: ctl-login
backend:
  kind: memory
listeners:
  - name: dev
    kind: grpc
    bind: 127.0.0.1:0
    expose: [internal]
control:
  bind: 127.0.0.1:0
  ui:
    enabled: false
ops:
  bind: 127.0.0.1:0
auth:
  client:
    issuer: https://ostrel.e2e.invalid
    signing_keys_env: OSTREL_SIGNING_KEYS
  authz:
    default_call: 'true'
    default_serve: 'true'
  control:
    issuers:
      - name: corp
        issuer: {issuer}
        audiences: [{CLI_CLIENT}]
        attributes:
          subject: claims.sub
          email: claims.email
    roles:
      viewer: \"has(control.email)\"
    cli:
      issuer: corp
      client_id: {CLI_CLIENT}
"
    )
}

fn ctl(home: &std::path::Path, control: &str, arguments: &[&str]) -> Command {
    let mut command = Command::new(node_binary());
    command
        .env_clear()
        .env("HOME", home)
        .args(["--server", control, "ctl"])
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    command
}

#[tokio::test(flavor = "multi_thread")]
async fn ctl_login_by_pkce_against_a_node_whose_issuer_has_no_device_grant_is_cached_and_good_for_a_read()
-> Test {
    let issuer = FakeOidcIssuer::start(
        OidcClient {
            client_id: CLI_CLIENT.to_owned(),
            client_secret: None,
            redirect_uri: "http://127.0.0.1/callback".to_owned(),
        },
        std::time::SystemTime::now(),
    )
    .await;
    issuer.issue_signed_access_tokens();
    issuer.sign_in_as(&json!({"sub": "ann", "email": "ann@acme.example"}));
    let node = DevNode::serve(
        &node_binary(),
        config(&issuer.issuer()),
        vec![("OSTREL_SIGNING_KEYS".to_owned(), signing_keys())],
    )
    .await?;
    let control = node.control_url();
    let home = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("ctl-login-home-{}", node.control_port()));
    std::fs::create_dir_all(&home)?;

    let mut login = ctl(&home, &control, &["login"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let mut lines = BufReader::new(login.stderr.take().ok_or("no stderr")?).lines();
    let address = bounded("the address to open", GRACE, async {
        while let Some(line) = lines.next_line().await.ok().flatten() {
            if line.starts_with(&issuer.issuer()) {
                return Some(line);
            }
        }
        None
    })
    .await?
    .ok_or("the login printed no address")?;
    let back = issuer.sign_in(&address);
    let answered = reqwest::get(&back).await?;
    assert!(answered.status().is_success(), "{}", answered.status());
    let finished = bounded("the login ending", GRACE * 3, login.wait_with_output()).await??;
    let said = String::from_utf8_lossy(&finished.stdout).into_owned();

    let whoami = bounded(
        "whoami",
        GRACE,
        ctl(&home, &control, &["--output", "json", "whoami"]).output(),
    )
    .await??;
    let nodes = bounded(
        "a read",
        GRACE,
        ctl(&home, &control, &["--output", "json", "nodes", "list"]).output(),
    )
    .await??;

    assert!(finished.status.success(), "{finished:?}");
    assert!(
        said.ends_with(&format!("logged in to {control}\n")),
        "{said}"
    );
    let who: Value = serde_json::from_slice(&whoami.stdout)?;
    assert_eq!(who["subject"], json!("ann"), "{who}");
    assert_eq!(who["tokenSource"], json!("cache"), "{who}");
    assert!(nodes.status.success(), "{nodes:?}");
    let listed: Value = serde_json::from_slice(&nodes.stdout)?;
    assert_eq!(listed.as_array().map(Vec::len), Some(1), "{listed}");
    std::fs::remove_dir_all(&home)?;
    let exchanged = issuer.token_requests();
    assert_eq!(exchanged.len(), 1);
    assert_eq!(exchanged[0].form["grant_type"], "authorization_code");
    Ok(())
}
