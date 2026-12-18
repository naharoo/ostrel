//! `ostrel ctl login` where the issuer has no device authorization grant: the authorization code flow with PKCE,
//! the code received on a loopback port, against the fake issuer.

use std::sync::{Arc, Mutex};

use ostrel_testkit::oidc::{FakeOidcIssuer, OidcClient, query_of};
use serde_json::json;

use super::*;

const CLIENT: &str = "ostrel-cli";
const LOOPBACK: &str = "http://127.0.0.1/callback";

/// What the person at the browser does with the address the login opens.
#[derive(Clone, Copy)]
enum Does {
    /// Signs in and is sent back to the CLI.
    SignsIn,
    /// Signs in, but the address the issuer sends the browser back to carries another state.
    ReturnsAnotherState,
    /// Is sent first to a path the CLI does not serve, as a browser asks for an icon, and then signs in.
    AsksForTheIconFirst,
    /// Signs in, and the address carries no code.
    ReturnsNoCode,
}

struct Person {
    issuer: Arc<FakeOidcIssuer>,
    does: Does,
    opened: Mutex<Vec<String>>,
}

impl Person {
    fn new(issuer: &Arc<FakeOidcIssuer>, does: Does) -> Self {
        Self {
            issuer: Arc::clone(issuer),
            does,
            opened: Mutex::new(Vec::new()),
        }
    }

    fn opened(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
    }
}

impl Browser for Person {
    fn open(&self, url: &str) {
        self.opened.lock().unwrap().push(url.to_owned());
        let back = self.issuer.sign_in(url);
        let visits: Vec<String> = match self.does {
            Does::SignsIn => vec![back],
            Does::ReturnsAnotherState => {
                vec![back.replace("state=", "state=forged-")]
            }
            Does::AsksForTheIconFirst => {
                let origin = back
                    .split_once("/callback")
                    .map_or("", |(origin, _rest)| origin);
                vec![format!("{origin}/favicon.ico"), back]
            }
            Does::ReturnsNoCode => {
                let origin = back
                    .split_once("/callback")
                    .map_or("", |(origin, _rest)| origin);
                let state = query_of(&back)["state"].clone();
                vec![format!("{origin}/callback?state={state}")]
            }
        };
        tokio::spawn(async move {
            let http = reqwest::Client::new();
            for visit in visits {
                if http.get(&visit).send().await.is_err() {
                    tracing::warn!("the fake browser could not visit {visit}");
                }
            }
        });
    }
}

async fn issuer() -> Arc<FakeOidcIssuer> {
    let issuer = FakeOidcIssuer::start(
        OidcClient {
            client_id: CLIENT.to_owned(),
            client_secret: None,
            redirect_uri: LOOPBACK.to_owned(),
        },
        std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
    )
    .await;
    issuer.sign_in_as(&json!({"sub": "ann"}));
    Arc::new(issuer)
}

/// A control plane that names the fake issuer, with the `audience` it asks for where there is one.
async fn control_naming(issuer: &FakeOidcIssuer, audience: Option<&str>) -> ScriptedControl {
    let audience = audience.map_or_else(String::new, |audience| {
        format!(",\"audience\":\"{audience}\"")
    });
    let named = format!(
        "{{\"issuer\":\"{}\",\"clientId\":\"{CLIENT}\",\"scopes\":[\"openid\",\"offline_access\"]{audience}}}",
        issuer.issuer()
    );
    ScriptedControl::start_by_path(|_url| vec![("/api/v1/login", Answer::json(200, &named))]).await
}

async fn login_as(
    issuer: &Arc<FakeOidcIssuer>,
    control: &ScriptedControl,
    home: &tempfile::TempDir,
    does: Does,
) -> (Ran, Person) {
    let person = Person::new(issuer, does);
    let ran = ctl_with(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
        &person,
    )
    .await;
    (ran, person)
}

fn store(home: &tempfile::TempDir) -> CredentialStore {
    CredentialStore::in_environment(&environment(home.path(), None)).unwrap()
}

#[tokio::test]
async fn an_issuer_without_the_device_grant_is_logged_in_to_by_the_code_flow_with_pkce_and_the_login_is_cached()
 {
    let issuer = issuer().await;
    let control = control_naming(&issuer, None).await;
    let home = tempfile::tempdir().unwrap();

    let (ran, person) = login_as(&issuer, &control, &home, Does::SignsIn).await;

    assert_eq!(
        (ran.exit, ran.out.as_str()),
        (Exit::Ok, format!("logged in to {}\n", control.url).as_str())
    );
    let opened = person.opened();
    assert_eq!(opened.len(), 1);
    let query = query_of(&opened[0]);
    assert!(
        opened[0].starts_with(&format!("{}/authorize?", issuer.issuer())),
        "{}",
        opened[0]
    );
    assert_eq!(query["response_type"], "code");
    assert_eq!(query["client_id"], CLIENT);
    assert_eq!(query["scope"], "openid offline_access");
    assert_eq!(query["code_challenge_method"], "S256");
    assert!(query["code_challenge"].len() >= 43, "{query:?}");
    assert!(query["state"].len() >= 22, "{query:?}");
    assert!(
        query["redirect_uri"].starts_with("http://127.0.0.1:"),
        "{query:?}"
    );
    assert!(query["redirect_uri"].ends_with("/callback"), "{query:?}");
    assert!(!query.contains_key("audience"), "{query:?}");
    let exchanged = issuer.token_requests();
    assert_eq!(exchanged.len(), 1);
    assert_eq!(exchanged[0].form["grant_type"], "authorization_code");
    assert_eq!(exchanged[0].form["client_id"], CLIENT);
    assert_eq!(exchanged[0].form["redirect_uri"], query["redirect_uri"]);
    assert!(exchanged[0].form["code_verifier"].len() >= 43);
    let login = store(&home).find(&control.url).unwrap().unwrap();
    assert_eq!(login.access.bearer(), "fake-access-token");
    assert_eq!(
        login.refresh.as_ref().map(RefreshToken::secret),
        Some("fake-refresh-token")
    );
    assert_eq!(login.issuer, issuer.issuer());
    assert_eq!(login.expires_at_unix, Some(NOW_UNIX + 300));
}

#[tokio::test]
async fn the_login_says_which_server_and_issuer_and_prints_the_address_whether_or_not_a_browser_opens()
 {
    let issuer = issuer().await;
    let control = control_naming(&issuer, None).await;
    let home = tempfile::tempdir().unwrap();

    let (ran, person) = login_as(&issuer, &control, &home, Does::SignsIn).await;

    let opened = person.opened();
    assert_eq!(
        ran.err,
        format!(
            "Logging in to {} through {}\nOpening a browser to log in. If it does not open, open this address:\n{}\n",
            control.url,
            issuer.issuer(),
            opened[0]
        )
    );
}

#[tokio::test]
async fn the_address_the_issuer_sends_the_browser_to_is_the_loopback_of_this_machine_and_only_that()
{
    let issuer = issuer().await;
    let control = control_naming(&issuer, None).await;
    let home = tempfile::tempdir().unwrap();

    let (_ran, person) = login_as(&issuer, &control, &home, Does::SignsIn).await;

    let query = query_of(&person.opened()[0]);
    let redirect = &query["redirect_uri"];
    let port = redirect
        .strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix("/callback"))
        .expect("a loopback address");
    assert!(port.parse::<u16>().is_ok(), "{redirect}");
}

#[tokio::test]
async fn an_audience_the_control_plane_names_goes_with_the_authorization_request() {
    let issuer = issuer().await;
    let control = control_naming(&issuer, Some("https://ostrel.acme.example/api")).await;
    let home = tempfile::tempdir().unwrap();

    let (ran, person) = login_as(&issuer, &control, &home, Does::SignsIn).await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(
        query_of(&person.opened()[0])["audience"],
        "https://ostrel.acme.example/api"
    );
}

#[tokio::test]
async fn a_request_for_another_path_is_answered_and_the_login_goes_on_waiting_for_the_callback() {
    let issuer = issuer().await;
    let control = control_naming(&issuer, None).await;
    let home = tempfile::tempdir().unwrap();

    let (ran, _person) = login_as(&issuer, &control, &home, Does::AsksForTheIconFirst).await;

    assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
    assert!(store(&home).find(&control.url).unwrap().is_some());
}

#[tokio::test]
async fn a_person_who_denies_the_login_at_the_issuer_ends_it_and_nothing_is_cached() {
    let issuer = issuer().await;
    issuer.sign_in_nobody();
    let control = control_naming(&issuer, None).await;
    let home = tempfile::tempdir().unwrap();

    let (ran, _person) = login_as(&issuer, &control, &home, Does::SignsIn).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err.ends_with("the login was denied at the issuer\n"),
        "{}",
        ran.err
    );
    assert_eq!(issuer.token_requests().len(), 0);
    assert!(store(&home).find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn a_callback_that_carries_another_state_ends_the_login_and_exchanges_no_code() {
    let issuer = issuer().await;
    let control = control_naming(&issuer, None).await;
    let home = tempfile::tempdir().unwrap();

    let (ran, _person) = login_as(&issuer, &control, &home, Does::ReturnsAnotherState).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err.ends_with(
            "the browser came back with a state this login did not send: nothing was exchanged\n"
        ),
        "{}",
        ran.err
    );
    assert_eq!(issuer.token_requests().len(), 0);
    assert!(store(&home).find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn a_callback_with_no_code_and_no_error_ends_the_login() {
    let issuer = issuer().await;
    let control = control_naming(&issuer, None).await;
    let home = tempfile::tempdir().unwrap();

    let (ran, person) = login_as(&issuer, &control, &home, Does::ReturnsNoCode).await;

    assert_eq!(person.opened().len(), 1);
    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err
            .ends_with("the browser came back with no code and no error\n"),
        "{}",
        ran.err
    );
}

#[tokio::test]
async fn a_code_the_token_endpoint_refuses_is_refused_by_the_issuers_reason() {
    let issuer = issuer().await;
    issuer.refuse_next_token_request("invalid_grant");
    let control = control_naming(&issuer, None).await;
    let home = tempfile::tempdir().unwrap();

    let (ran, _person) = login_as(&issuer, &control, &home, Does::SignsIn).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err
            .ends_with("the issuer refused the login: invalid_grant\n"),
        "{}",
        ran.err
    );
    assert!(store(&home).find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn an_authorization_endpoint_that_is_plain_http_to_another_machine_is_refused_before_a_browser_opens()
 {
    let issuer = ScriptedControl::start_with(|url| {
        vec![Answer::json(
            200,
            &format!(
                "{{\"issuer\":\"{url}\",\"authorization_endpoint\":\"http://idp.example/authorize\",\"token_endpoint\":\"{url}/token\"}}"
            ),
        )]
    })
    .await;
    let control = control_of(&issuer.url).await;
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        "the endpoint `http://idp.example/authorize` is not https and not on this machine: refusing to log in over a connection others can read; give --insecure-http to allow it\n"
    );
}

#[tokio::test]
async fn an_audience_the_control_plane_names_goes_with_the_device_authorization_too() {
    let issuer = ScriptedControl::start_with(|url| {
        vec![
            Answer::json(200, &discovery(url)),
            Answer::json(200, &device(Some(5), 600)),
            Answer::json(200, &tokens(3600)),
        ]
    })
    .await;
    let named = format!(
        "{{\"issuer\":\"{}\",\"clientId\":\"ostrel-cli\",\"audience\":\"https://ostrel.acme.example/api\"}}",
        issuer.url
    );
    let control =
        ScriptedControl::start_by_path(|_url| vec![("/api/v1/login", Answer::json(200, &named))])
            .await;
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
    let device_request = issuer
        .seen()
        .into_iter()
        .find(|seen| seen.path == "/device")
        .expect("the device authorization is asked");
    assert_eq!(
        device_request.body,
        "client_id=ostrel-cli&scope=openid&audience=https%3A%2F%2Fostrel.acme.example%2Fapi"
    );
}

#[tokio::test]
async fn a_discovery_whose_audience_is_not_text_is_refused_by_the_field() {
    let issuer = ScriptedControl::start_with(|url| vec![Answer::json(200, &discovery(url))]).await;
    let named = format!(
        "{{\"issuer\":\"{}\",\"clientId\":\"ostrel-cli\",\"audience\":7}}",
        issuer.url
    );
    let control =
        ScriptedControl::start_by_path(|_url| vec![("/api/v1/login", Answer::json(200, &named))])
            .await;
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        "the issuer's login discovery answer has no `audience`\n"
    );
}
