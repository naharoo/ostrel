use super::*;

use std::ffi::OsString;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use clap::Parser as _;
use ostrel_backend::ManualClock;
use ostrel_config::SecretSource;
use ostrel_gateway_proto::identifiers::Ts;

use crate::cli::{Cli, Command};
use crate::credentials::{Credential, CredentialStore, RefreshToken};
use crate::io::Io;
use crate::run::Exit;
use crate::test_support::scripted_control::{Answer, ScriptedControl};
use crate::token::Token;

const NOW_UNIX: i64 = 1_700_000_000;
const BOUND: Duration = Duration::from_secs(10);
const ACCESS: &str = "issued-access-token";
const REFRESH: &str = "issued-refresh-token";
const DEVICE: &str = "issued-device-code";
const FIVE: Duration = Duration::from_secs(5);

struct Recording(Mutex<Vec<Duration>>);

#[async_trait::async_trait]
impl Sleeper for Recording {
    async fn sleep(&self, duration: Duration) {
        self.0.lock().unwrap().push(duration);
    }
}

struct Ran {
    exit: Exit,
    out: String,
    err: String,
    slept: Vec<Duration>,
}

fn clock() -> ManualClock {
    ManualClock::new(Ts::try_from(NOW_UNIX * 1_000_000).expect("a time"))
}

fn environment(
    home: &Path,
    token: Option<&'static str>,
) -> impl Fn(&str) -> Option<OsString> + use<> {
    let home = home.as_os_str().to_owned();
    move |name| match name {
        "XDG_CONFIG_HOME" => Some(home.clone()),
        "OSTREL_TOKEN" => token.map(OsString::from),
        _ => None,
    }
}

/// The browser of a test whose login has no use for one.
struct Unreached;

impl Browser for Unreached {
    fn open(&self, url: &str) {
        panic!("no browser is expected to open {url}");
    }
}

async fn ctl(arguments: &[&str], env: &dyn Fn(&str) -> Option<OsString>) -> Ran {
    ctl_with(arguments, env, &Unreached).await
}

async fn ctl_with(
    arguments: &[&str],
    env: &dyn Fn(&str) -> Option<OsString>,
    browser: &dyn Browser,
) -> Ran {
    let cli = Cli::try_parse_from(std::iter::once("ostrel").chain(arguments.iter().copied()))
        .expect("the arguments parse");
    let Command::Ctl(args) = &cli.command else {
        panic!("not a ctl command");
    };
    let (mut out, mut err, mut input) = (Vec::new(), Vec::new(), &b""[..]);
    let mut io = Io {
        out: &mut out,
        err: &mut err,
        input: &mut input,
        secrets: SecretSource {
            env_var: env,
            read_file: &|_| Err(io::Error::other("no files")),
        },
    };
    let sleeper = Recording(Mutex::new(Vec::new()));
    let exit = tokio::time::timeout(
        BOUND,
        crate::ctl::run::run_with(&cli, args, &mut io, &clock(), &sleeper, browser),
    )
    .await
    .expect("the command ends within the bound");
    Ran {
        exit,
        out: String::from_utf8(out).expect("text"),
        err: String::from_utf8(err).expect("text"),
        slept: sleeper.0.into_inner().unwrap(),
    }
}

fn discovery(issuer: &str) -> String {
    format!(
        "{{\"device_authorization_endpoint\":\"{issuer}/device\",\"token_endpoint\":\"{issuer}/token\",\"issuer\":\"{issuer}\"}}"
    )
}

fn device(interval: Option<u64>, expires_in: u64) -> String {
    let interval = interval.map_or_else(String::new, |seconds| format!(",\"interval\":{seconds}"));
    format!(
        "{{\"device_code\":\"{DEVICE}\",\"user_code\":\"WDJB-MJHT\",\"verification_uri\":\"https://idp.example/activate\",\"expires_in\":{expires_in}{interval}}}"
    )
}

fn tokens(expires_in: u64) -> String {
    format!(
        "{{\"access_token\":\"{ACCESS}\",\"refresh_token\":\"{REFRESH}\",\"token_type\":\"Bearer\",\"expires_in\":{expires_in}}}"
    )
}

fn error(code: &str) -> Answer {
    Answer::json(400, &format!("{{\"error\":\"{code}\"}}"))
}

const WHOAMI_FROM_CACHE: &str =
    "role         viewer\nroles        [\"viewer\"]\nsubject      alice\ntokenSource  cache\n";

const ME: &str = "{\"role\":\"viewer\",\"roles\":[\"viewer\"],\"subject\":\"alice\"}";

/// A control plane that names `issuer` at its discovery route and answers `me` at its own.
async fn control_of(issuer: &str) -> ScriptedControl {
    let named = format!("{{\"issuer\":\"{issuer}\",\"clientId\":\"ostrel-cli\"}}");
    ScriptedControl::start_by_path(|_url| {
        vec![
            ("/api/v1/login", Answer::json(200, &named)),
            ("/api/v1/me", Answer::json(200, ME)),
        ]
    })
    .await
}

struct Rig {
    issuer: ScriptedControl,
    control: ScriptedControl,
    home: tempfile::TempDir,
}

/// An issuer that answers its discovery document first and then `rest`, and a control plane naming it.
async fn rig(rest: Vec<Answer>) -> Rig {
    rig_answering(|url| Answer::json(200, &discovery(url)), rest).await
}

/// [`rig`] whose issuer answers its configuration request with `configuration`.
async fn rig_answering(configuration: impl FnOnce(&str) -> Answer, rest: Vec<Answer>) -> Rig {
    let issuer = ScriptedControl::start_with(|url| {
        let mut answers = vec![configuration(url)];
        answers.extend(rest);
        answers
    })
    .await;
    let control = control_of(&issuer.url).await;
    Rig {
        issuer,
        control,
        home: tempfile::tempdir().unwrap(),
    }
}

impl Rig {
    async fn login(&self) -> Ran {
        ctl(
            &["--server", &self.control.url, "ctl", "login"],
            &environment(self.home.path(), None),
        )
        .await
    }

    fn store(&self) -> CredentialStore {
        CredentialStore::in_environment(&environment(self.home.path(), None)).unwrap()
    }

    fn tokens_requested(&self) -> usize {
        self.issuer
            .seen()
            .iter()
            .filter(|seen| seen.path == "/token")
            .count()
    }
}

#[tokio::test]
async fn a_login_asks_the_device_grant_and_caches_what_it_is_given() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.out, format!("logged in to {}\n", rig.control.url));
    assert_eq!(
        ran.err,
        format!(
            "Logging in to {} through {}\nTo log in, open https://idp.example/activate and enter the code WDJB-MJHT\n",
            rig.control.url, rig.issuer.url
        )
    );
    assert_eq!(ran.slept, vec![FIVE]);
    let control_seen = rig.control.seen();
    assert_eq!(control_seen.len(), 1);
    assert_eq!(
        (
            control_seen[0].method.as_str(),
            control_seen[0].path.as_str(),
            control_seen[0].authorization.as_deref()
        ),
        ("GET", "/api/v1/login", None)
    );
    let seen: Vec<_> = rig
        .issuer
        .seen()
        .into_iter()
        .map(|seen| (seen.method, seen.path, seen.content_type, seen.body))
        .collect();
    let form = Some("application/x-www-form-urlencoded".to_owned());
    assert_eq!(
        seen,
        vec![
            (
                "GET".to_owned(),
                "/.well-known/openid-configuration".to_owned(),
                None,
                String::new()
            ),
            (
                "POST".to_owned(),
                "/device".to_owned(),
                form.clone(),
                "client_id=ostrel-cli&scope=openid".to_owned()
            ),
            (
                "POST".to_owned(),
                "/token".to_owned(),
                form,
                format!(
                    "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code&device_code={DEVICE}&client_id=ostrel-cli"
                )
            ),
        ]
    );
    let login = rig.store().find(&rig.control.url).unwrap().unwrap();
    assert_eq!(login.issuer, rig.issuer.url);
    assert_eq!(login.access.bearer(), ACCESS);
    assert_eq!(login.expires_at_unix, Some(NOW_UNIX + 3600));
    assert_eq!(
        login.refresh.as_ref().map(RefreshToken::secret),
        Some(REFRESH)
    );
}

#[tokio::test]
async fn a_complete_verification_uri_is_offered_too() {
    let with_complete = format!(
        "{{\"device_code\":\"{DEVICE}\",\"user_code\":\"WDJB-MJHT\",\"verification_uri\":\"https://idp.example/activate\",\"verification_uri_complete\":\"https://idp.example/activate?user_code=WDJB-MJHT\",\"expires_in\":600}}"
    );
    let rig = rig(vec![
        Answer::json(200, &with_complete),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(
        ran.err,
        format!(
            "Logging in to {} through {}\nTo log in, open https://idp.example/activate and enter the code WDJB-MJHT\nOr open https://idp.example/activate?user_code=WDJB-MJHT\n",
            rig.control.url, rig.issuer.url
        )
    );
}

#[tokio::test]
async fn a_login_waits_the_interval_before_every_poll_while_the_login_is_pending() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        error("authorization_pending"),
        error("authorization_pending"),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.slept, vec![FIVE, FIVE, FIVE]);
    assert_eq!(rig.tokens_requested(), 3);
}

#[tokio::test]
async fn each_slow_down_lengthens_the_wait_by_five_seconds() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        error("slow_down"),
        error("authorization_pending"),
        error("slow_down"),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(
        ran.slept,
        vec![
            FIVE,
            Duration::from_secs(10),
            Duration::from_secs(10),
            Duration::from_secs(15)
        ]
    );
}

#[tokio::test]
async fn an_issuer_that_names_no_interval_is_polled_every_five_seconds() {
    let rig = rig(vec![
        Answer::json(200, &device(None, 600)),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.slept, vec![FIVE]);
}

#[tokio::test]
async fn an_interval_of_zero_is_polled_every_second_rather_than_without_pause() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(0), 600)),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.slept, vec![Duration::from_secs(1)]);
}

#[tokio::test]
async fn a_login_denied_at_the_issuer_is_refused_and_caches_nothing() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        error("access_denied"),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert!(
        ran.err.ends_with("the login was denied at the issuer\n"),
        "{}",
        ran.err
    );
    assert!(!rig.store().path().exists());
}

#[tokio::test]
async fn a_device_code_the_issuer_says_expired_says_to_log_in_again() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        error("expired_token"),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err.ends_with(
            "the device code expired before the login was approved: run `ostrel ctl login` again\n"
        ),
        "{}",
        ran.err
    );
}

#[tokio::test]
async fn a_login_not_approved_by_the_second_the_code_lives_to_is_given_up() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 9)),
        error("authorization_pending"),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err.ends_with(
            "the device code expired before the login was approved: run `ostrel ctl login` again\n"
        ),
        "{}",
        ran.err
    );
    assert_eq!(ran.slept, vec![FIVE]);
    assert_eq!(rig.tokens_requested(), 1);
}

#[tokio::test]
async fn a_poll_exactly_at_the_second_the_code_lives_to_is_still_made() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 10)),
        error("authorization_pending"),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.slept, vec![FIVE, FIVE]);
}

#[tokio::test]
async fn an_error_the_grant_does_not_know_is_refused_by_its_code() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        error("invalid_grant"),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err
            .ends_with("the issuer refused the login: invalid_grant\n"),
        "{}",
        ran.err
    );
}

#[tokio::test]
async fn an_issuer_without_the_device_grant_says_to_use_the_environment_token() {
    let issuer = ScriptedControl::start_with(|url| {
        vec![Answer::json(
            200,
            &format!("{{\"issuer\":\"{url}\",\"token_endpoint\":\"{url}/token\"}}"),
        )]
    })
    .await;
    let control = ScriptedControl::start(vec![Answer::json(
        200,
        &format!(
            "{{\"issuer\":\"{}\",\"clientId\":\"ostrel-cli\"}}",
            issuer.url
        ),
    )])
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
        format!(
            "the issuer `{}` offers neither a device authorization grant nor an authorization endpoint: use `OSTREL_TOKEN`\n",
            issuer.url
        )
    );
    assert_eq!(issuer.seen().len(), 1);
}

#[tokio::test]
async fn an_issuer_that_names_no_token_endpoint_is_refused() {
    let issuer = ScriptedControl::start_with(|url| {
        vec![Answer::json(
            200,
            &format!("{{\"issuer\":\"{url}\",\"device_authorization_endpoint\":\"{url}/device\"}}"),
        )]
    })
    .await;
    let control = ScriptedControl::start(vec![Answer::json(
        200,
        &format!(
            "{{\"issuer\":\"{}\",\"clientId\":\"ostrel-cli\"}}",
            issuer.url
        ),
    )])
    .await;
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    assert_eq!(
        ran.err,
        format!("the issuer `{}` names no token endpoint\n", issuer.url)
    );
    assert_eq!(issuer.seen().len(), 1);
}

#[tokio::test]
async fn a_node_without_a_cli_login_says_so_and_asks_no_issuer() {
    let control = ScriptedControl::start(vec![Answer::problem(
        404,
        "{\"type\":\"urn:ostrel:control:not-found\",\"title\":\"Not found\",\"status\":404,\"detail\":\"this control plane configures no `auth.control.cli`: use `OSTREL_TOKEN`\"}",
    )])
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
        "Not found (404): this control plane configures no `auth.control.cli`: use `OSTREL_TOKEN`\n"
    );
}

async fn control_naming(issuer: &str) -> ScriptedControl {
    ScriptedControl::start(vec![Answer::json(
        200,
        &format!("{{\"issuer\":\"{issuer}\",\"clientId\":\"ostrel-cli\"}}"),
    )])
    .await
}

#[tokio::test]
async fn an_issuer_that_is_not_https_and_not_this_machine_is_refused_before_it_is_asked() {
    let control = control_naming("http://login.acme.com").await;
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        "the endpoint `http://login.acme.com` is not https and not on this machine: refusing to log in over a connection others can read; give --insecure-http to allow it\n"
    );
}

#[tokio::test]
async fn an_endpoint_the_discovery_names_must_be_secure_too() {
    let issuer = ScriptedControl::start_with(|url| {
        vec![Answer::json(
            200,
            &format!("{{\"issuer\":\"{url}\",\"device_authorization_endpoint\":\"http://idp.example/device\",\"token_endpoint\":\"{url}/token\"}}"),
        )]
    })
    .await;
    let control = control_naming(&issuer.url).await;
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    assert_eq!(
        ran.err,
        "the endpoint `http://idp.example/device` is not https and not on this machine: refusing to log in over a connection others can read; give --insecure-http to allow it\n"
    );
    assert_eq!(issuer.seen().len(), 1);
}

#[test]
fn only_https_and_this_machine_are_secure() {
    for (url, secure) in [
        ("https://login.acme.com", true),
        ("https://login.acme.com/realms/a", true),
        ("http://127.0.0.1:8080", true),
        ("http://127.0.0.1", true),
        ("http://localhost:8080/x", true),
        ("http://[::1]:8080", true),
        ("http://login.acme.com", false),
        ("http://localhost.evil.example", false),
        ("http://127.0.0.1.evil.example", false),
        ("http://10.0.0.1", false),
        ("ftp://localhost", false),
        ("not a url", false),
    ] {
        assert_eq!(is_secure(url), secure, "{url}");
    }
}

#[tokio::test]
async fn a_device_authorization_the_issuer_refuses_is_refused_with_its_reason() {
    let rig = rig(vec![Answer::json(
        400,
        "{\"error\":\"invalid_client\",\"error_description\":\"unknown client\"}",
    )])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err.ends_with(
            "the issuer refused the device authorization: invalid_client (unknown client)\n"
        ),
        "{}",
        ran.err
    );
}

#[tokio::test]
async fn a_device_authorization_without_a_device_code_is_refused_by_the_field() {
    let rig = rig(vec![Answer::json(
        200,
        "{\"user_code\":\"A\",\"verification_uri\":\"https://idp.example/a\",\"expires_in\":60}",
    )])
    .await;

    let ran = rig.login().await;

    assert!(
        ran.err
            .ends_with("the issuer's device authorization answer has no `device_code`\n"),
        "{}",
        ran.err
    );
}

#[tokio::test]
async fn an_answer_that_is_not_json_is_refused_without_quoting_it() {
    let issuer = ScriptedControl::start(vec![Answer {
        status: 200,
        content_type: "text/html",
        body: format!("<html>{ACCESS}</html>"),
        location: None,
    }])
    .await;
    let control = control_naming(&issuer.url).await;
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    assert_eq!(
        ran.err,
        format!(
            "the issuer at `{}/.well-known/openid-configuration` answered 200 without JSON\n",
            issuer.url
        )
    );
}

#[tokio::test]
async fn a_login_names_no_control_plane_without_one() {
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(&["ctl", "login"], &environment(home.path(), None)).await;

    assert_eq!(
        ran.err,
        "no control plane is named: give --server or set OSTREL_CONTROL_URL\n"
    );
}

#[tokio::test]
async fn a_login_with_no_place_for_the_file_asks_nobody() {
    let control = ScriptedControl::start(vec![]).await;

    let ran = ctl(&["--server", &control.url, "ctl", "login"], &|_| None).await;

    assert_eq!(
        ran.err,
        "no place for the credentials: set `XDG_CONFIG_HOME` or `HOME`\n"
    );
    assert_eq!(control.seen().len(), 0);
}

#[tokio::test]
async fn the_file_a_login_writes_is_private() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    rig.login().await;

    let file = rig.store().path().to_path_buf();
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(file.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
}

#[tokio::test]
async fn a_file_others_can_read_is_not_written_over_by_a_login() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        Answer::json(200, &tokens(3600)),
    ])
    .await;
    rig.store()
        .put(
            "http://other.example",
            &Credential {
                access: Token::new("a".to_owned()),
                expires_at_unix: Some(1),
                issuer: "https://idp.example".to_owned(),
                refresh: None,
            },
        )
        .unwrap();
    std::fs::set_permissions(rig.store().path(), std::fs::Permissions::from_mode(0o644)).unwrap();

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err.contains("is accessible to others (mode 0644)"),
        "{}",
        ran.err
    );
    assert_eq!(rig.tokens_requested(), 0);
}

#[tokio::test]
async fn logins_to_two_control_planes_live_side_by_side() {
    let first = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        Answer::json(200, &tokens(3600)),
    ])
    .await;
    first.login().await;
    let second_issuer = ScriptedControl::start_with(|url| {
        vec![
            Answer::json(200, &discovery(url)),
            Answer::json(200, &device(Some(5), 600)),
            Answer::json(
                200,
                "{\"token_type\":\"Bearer\",\"access_token\":\"second-access\",\"expires_in\":60}",
            ),
        ]
    })
    .await;
    let second_control = control_naming(&second_issuer.url).await;

    let ran = ctl(
        &["--server", &second_control.url, "ctl", "login"],
        &environment(first.home.path(), None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    let store = first.store();
    assert_eq!(
        store
            .find(&first.control.url)
            .unwrap()
            .unwrap()
            .access
            .bearer(),
        ACCESS
    );
    let second = store.find(&second_control.url).unwrap().unwrap();
    assert_eq!(
        (
            second.access.bearer(),
            second.expires_at_unix.unwrap(),
            second.refresh
        ),
        ("second-access", NOW_UNIX + 60, None)
    );
}

#[test]
fn no_secret_of_the_grant_prints_by_debug() {
    assert_eq!(
        format!("{:?}", DeviceCode::new(DEVICE.to_owned())),
        "DeviceCode(<redacted>)"
    );
}

#[tokio::test]
async fn nothing_a_login_prints_holds_a_token_or_the_device_code() {
    let secrets = [ACCESS, REFRESH, DEVICE];
    let succeeded = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        error("authorization_pending"),
        Answer::json(200, &tokens(3600)),
    ])
    .await;
    let denied = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        error("access_denied"),
    ])
    .await;
    let malformed = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        Answer::json(
            200,
            &format!("{{\"token_type\":\"Bearer\",\"access_token\":\"{ACCESS}\",\"refresh_token\":\"{REFRESH}\"}}"),
        ),
    ])
    .await;

    let mut shown = String::new();
    for rig in [&succeeded, &denied, &malformed] {
        let ran = rig.login().await;
        shown.push_str(&ran.out);
        shown.push_str(&ran.err);
    }

    for secret in secrets {
        assert!(!shown.contains(secret), "{secret} was printed");
    }
    assert!(shown.contains("WDJB-MJHT"));
}

mod refresh {
    use super::*;

    const EXPIRED: i64 = NOW_UNIX - 60;
    const LIVE: i64 = NOW_UNIX + 60;
    const STALE_REFRESH: &str = "stale-refresh-token";

    /// A rig whose control plane answers the discovery and then the `me` route, and whose cache holds a
    /// login to it that expires at `expires_at`.
    pub(super) async fn cached(rest: Vec<Answer>, expires_at: i64, refresh: Option<&str>) -> Rig {
        cached_answering(
            |url| Answer::json(200, &discovery(url)),
            rest,
            expires_at,
            refresh,
        )
        .await
    }

    pub(super) async fn cached_answering(
        configuration: impl FnOnce(&str) -> Answer,
        rest: Vec<Answer>,
        expires_at: i64,
        refresh: Option<&str>,
    ) -> Rig {
        let issuer = ScriptedControl::start_with(|url| {
            let mut answers = vec![configuration(url)];
            answers.extend(rest);
            answers
        })
        .await;
        let control = control_of(&issuer.url).await;
        let rig = Rig {
            issuer,
            control,
            home: tempfile::tempdir().unwrap(),
        };
        rig.store()
            .put(
                &rig.control.url,
                &Credential {
                    access: Token::new("stale-access-token".to_owned()),
                    expires_at_unix: Some(expires_at),
                    issuer: rig.issuer.url.clone(),
                    refresh: refresh.map(|text| RefreshToken::new(text.to_owned())),
                },
            )
            .unwrap();
        rig
    }

    async fn whoami(rig: &Rig, token: Option<&'static str>) -> Ran {
        ctl(
            &["--server", &rig.control.url, "ctl", "whoami"],
            &environment(rig.home.path(), token),
        )
        .await
    }

    #[tokio::test]
    async fn an_expired_login_with_a_refresh_token_is_refreshed_once_before_the_command() {
        let rig = cached(
            vec![Answer::json(200, &tokens(3600))],
            EXPIRED,
            Some(STALE_REFRESH),
        )
        .await;

        let ran = whoami(&rig, None).await;

        assert_eq!(ran.exit, Exit::Ok);
        assert_eq!(ran.err, "");
        let issuer_seen = rig.issuer.seen();
        assert_eq!(
            (
                issuer_seen[1].method.as_str(),
                issuer_seen[1].path.as_str(),
                issuer_seen[1].body.as_str()
            ),
            (
                "POST",
                "/token",
                "grant_type=refresh_token&refresh_token=stale-refresh-token&client_id=ostrel-cli"
            )
        );
        assert_eq!(issuer_seen.len(), 2);
        let control_seen = rig.control.seen();
        assert_eq!(control_seen.len(), 2);
        assert_eq!(
            (
                control_seen[1].path.as_str(),
                control_seen[1].authorization.as_deref()
            ),
            ("/api/v1/me", Some("Bearer issued-access-token"))
        );
        let login = rig.store().find(&rig.control.url).unwrap().unwrap();
        assert_eq!(login.expires_at_unix, Some(NOW_UNIX + 3600));
        assert_eq!(
            login.refresh.as_ref().map(RefreshToken::secret),
            Some(REFRESH)
        );
    }

    #[tokio::test]
    async fn an_expired_login_is_refreshed_whichever_way_the_server_is_written() {
        for write in [
            |url: &str| format!("{url}/"),
            |url: &str| format!("{url}//"),
        ] {
            let rig = cached(
                vec![Answer::json(200, &tokens(3600))],
                EXPIRED,
                Some(STALE_REFRESH),
            )
            .await;
            let written = write(&rig.control.url);

            let ran = ctl(
                &["--server", &written, "ctl", "whoami"],
                &environment(rig.home.path(), None),
            )
            .await;

            assert_eq!(ran.exit, Exit::Ok, "{written}: {}", ran.err);
            assert_eq!(rig.tokens_requested(), 1, "{written}");
            let control_seen = rig.control.seen();
            assert_eq!(
                control_seen[1].authorization.as_deref(),
                Some("Bearer issued-access-token"),
                "{written}"
            );
            let login = rig.store().find(&rig.control.url).unwrap().unwrap();
            assert_eq!(login.access.bearer(), ACCESS, "{written}");
        }
    }

    #[tokio::test]
    async fn a_bad_command_line_is_refused_before_the_login_is_refreshed() {
        let rig = cached(
            vec![Answer::json(200, &tokens(3600))],
            EXPIRED,
            Some(STALE_REFRESH),
        )
        .await;
        let before = std::fs::read(rig.store().path()).unwrap();

        let ran = ctl(
            &[
                "--server",
                &rig.control.url,
                "ctl",
                "calls",
                "cancel-bulk",
                "--reason",
                "drain",
            ],
            &environment(rig.home.path(), None),
        )
        .await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(ran.out, "");
        assert_eq!(
            ran.err,
            "cancel-bulk needs at least one filter: --op, --client-id, --tenant or --state\n"
        );
        assert_eq!(rig.issuer.seen().len(), 0);
        assert_eq!(rig.control.seen().len(), 0);
        assert_eq!(std::fs::read(rig.store().path()).unwrap(), before);
    }

    #[tokio::test]
    async fn a_refresh_that_names_no_new_refresh_token_keeps_the_old_one() {
        let rig = cached(
            vec![Answer::json(
                200,
                "{\"token_type\":\"Bearer\",\"access_token\":\"new-access\",\"expires_in\":60}",
            )],
            EXPIRED,
            Some(STALE_REFRESH),
        )
        .await;

        let ran = whoami(&rig, None).await;

        assert_eq!(ran.exit, Exit::Ok);
        let login = rig.store().find(&rig.control.url).unwrap().unwrap();
        assert_eq!(login.access.bearer(), "new-access");
        assert_eq!(
            login.refresh.as_ref().map(RefreshToken::secret),
            Some(STALE_REFRESH)
        );
    }

    #[tokio::test]
    async fn a_refresh_the_issuer_refuses_says_to_log_in_again_and_leaves_the_cache() {
        let rig = cached(vec![error("invalid_grant")], EXPIRED, Some(STALE_REFRESH)).await;
        let before = std::fs::read(rig.store().path()).unwrap();

        let ran = whoami(&rig, None).await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(ran.out, "");
        assert_eq!(
            ran.err,
            format!(
                "the login to `{}` could not be refreshed (invalid_grant): run `ostrel ctl login`\n",
                rig.control.url
            )
        );
        assert_eq!(std::fs::read(rig.store().path()).unwrap(), before);
        assert_eq!(rig.control.seen().len(), 1);
    }

    #[tokio::test]
    async fn an_expired_login_without_a_refresh_token_asks_no_issuer() {
        let rig = cached(vec![], EXPIRED, None).await;

        let ran = whoami(&rig, None).await;

        assert_eq!(
            ran.err,
            format!(
                "the login to `{}` has expired: run `ostrel ctl login`\n",
                rig.control.url
            )
        );
        assert_eq!(rig.issuer.seen().len(), 0);
        assert_eq!(rig.control.seen().len(), 0);
    }

    #[tokio::test]
    async fn a_login_that_has_not_expired_is_not_refreshed() {
        let rig = cached(vec![], LIVE, Some(STALE_REFRESH)).await;

        let ran = whoami(&rig, None).await;

        assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
        assert_eq!(ran.out, WHOAMI_FROM_CACHE);
        assert_eq!(rig.issuer.seen().len(), 0);
        let control_seen = rig.control.seen();
        assert_eq!(control_seen.len(), 1);
        assert_eq!(
            (
                control_seen[0].path.as_str(),
                control_seen[0].authorization.as_deref()
            ),
            ("/api/v1/me", Some("Bearer stale-access-token"))
        );
    }

    #[tokio::test]
    async fn the_environment_token_leaves_an_expired_login_alone() {
        let rig = cached(vec![], EXPIRED, Some(STALE_REFRESH)).await;

        let ran = whoami(&rig, Some("env-token")).await;

        assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
        assert_eq!(ran.out, WHOAMI_FROM_CACHE.replace("cache", "environment"));
        assert_eq!(rig.issuer.seen().len(), 0);
        let control_seen = rig.control.seen();
        assert_eq!(control_seen.len(), 1);
        assert_eq!(
            control_seen[0].authorization.as_deref(),
            Some("Bearer env-token")
        );
    }

    #[tokio::test]
    async fn a_refresh_prints_no_token() {
        let rig = cached(
            vec![Answer::json(200, &tokens(3600))],
            EXPIRED,
            Some(STALE_REFRESH),
        )
        .await;

        let ran = whoami(&rig, None).await;

        for secret in [ACCESS, REFRESH, STALE_REFRESH, "stale-access-token"] {
            assert!(
                !ran.out.contains(secret) && !ran.err.contains(secret),
                "{secret}"
            );
        }
    }
}

#[tokio::test]
async fn the_instructions_of_a_login_never_carry_a_control_character_of_the_issuer() {
    let hostile = format!(
        "{{\"device_code\":\"{DEVICE}\",\"user_code\":\"AB\\u001b[2J\\u009bCD\\n\",\"verification_uri\":\"https://idp.example/\\u001b]0;x\\u0007\",\"verification_uri_complete\":\"https://idp.example/\\u009b31m\\u007f\",\"expires_in\":600}}"
    );
    let rig = rig(vec![
        Answer::json(200, &hostile),
        Answer::json(200, &tokens(3600)),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Ok);
    assert!(
        ran.err.ends_with(
            "To log in, open https://idp.example/\\x1b]0;x\\x07 and enter the code AB\\x1b[2J\\x9bCD\\x0a\nOr open https://idp.example/\\x9b31m\\x7f\n"
        ),
        "{}",
        ran.err
    );
}

#[tokio::test]
async fn what_the_issuer_says_in_a_refusal_never_carries_a_control_character() {
    let refused_device = rig(vec![Answer::json(
        400,
        "{\"error\":\"bad\\u001b[2J\",\"error_description\":\"x\\u009b\\ny\\u007f\"}",
    )])
    .await;
    let ran = refused_device.login().await;
    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err.ends_with(
            "the issuer refused the device authorization: bad\\x1b[2J (x\\x9b\\x0ay\\x7f)\n"
        ),
        "{}",
        ran.err
    );

    let refused_token = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        error("odd\\u001b[2J\\u009b"),
    ])
    .await;
    let ran = refused_token.login().await;
    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err
            .ends_with("the issuer refused the login: odd\\x1b[2J\\x9b\n"),
        "{}",
        ran.err
    );
}

#[tokio::test]
async fn a_token_endpoint_that_is_plain_http_to_another_machine_is_refused_before_the_device_is_asked()
 {
    let issuer = ScriptedControl::start_with(|url| {
        vec![Answer::json(
            200,
            &format!("{{\"issuer\":\"{url}\",\"device_authorization_endpoint\":\"{url}/device\",\"token_endpoint\":\"http://idp.example/token\"}}"),
        )]
    })
    .await;
    let control = control_naming(&issuer.url).await;
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        "the endpoint `http://idp.example/token` is not https and not on this machine: refusing to log in over a connection others can read; give --insecure-http to allow it\n"
    );
    assert_eq!(issuer.seen().len(), 1);
}

#[tokio::test]
async fn a_control_plane_that_is_plain_http_to_another_machine_is_refused_before_any_request() {
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", "http://ostrel.prod:7790", "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        "the endpoint `http://ostrel.prod:7790` is not https and not on this machine: refusing to log in over a connection others can read; give --insecure-http to allow it\n"
    );
}

#[tokio::test]
async fn an_issuer_that_redirects_is_an_error_naming_the_host_and_nothing_is_sent_there() {
    let elsewhere = ScriptedControl::start(vec![Answer::json(200, "{}")]).await;
    let issuer =
        ScriptedControl::start(vec![Answer::redirect(302, &format!("{}/x", elsewhere.url))]).await;
    let control = control_naming(&issuer.url).await;
    let home = tempfile::tempdir().unwrap();

    let ran = ctl(
        &["--server", &control.url, "ctl", "login"],
        &environment(home.path(), None),
    )
    .await;

    let host = elsewhere.url.trim_start_matches("http://");
    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        format!(
            "the issuer at `{}/.well-known/openid-configuration` redirects to `{host}`: a redirect is not followed, so nothing is sent there\n",
            issuer.url
        )
    );
    assert_eq!(elsewhere.seen(), Vec::new());
}

#[tokio::test]
async fn an_answer_of_the_token_endpoint_larger_than_the_limit_is_refused() {
    let rig = rig(vec![
        Answer::json(200, &device(Some(5), 600)),
        Answer::json(200, &format!("{{\"pad\":\"{}\"}}", "x".repeat(1 << 20))),
    ])
    .await;

    let ran = rig.login().await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        format!(
            "Logging in to {} through {}\nTo log in, open https://idp.example/activate and enter the code WDJB-MJHT\nthe issuer at `{}/token` answered more than 1048576 bytes\n",
            rig.control.url, rig.issuer.url, rig.issuer.url
        )
    );
}

mod configuration {
    use super::refresh::cached_answering;
    use super::*;

    fn other_issuer(url: &str) -> Answer {
        Answer::json(
            200,
            &discovery(url).replace(
                &format!("\"issuer\":\"{url}\""),
                "\"issuer\":\"https://evil.example\"",
            ),
        )
    }

    fn slashed_issuer(url: &str) -> Answer {
        Answer::json(
            200,
            &discovery(url).replace(
                &format!("\"issuer\":\"{url}\""),
                &format!("\"issuer\":\"{url}/\""),
            ),
        )
    }

    fn nameless(url: &str) -> Answer {
        Answer::json(
            200,
            &format!(
                "{{\"device_authorization_endpoint\":\"{url}/device\",\"token_endpoint\":\"{url}/token\"}}"
            ),
        )
    }

    fn not_found(_url: &str) -> Answer {
        Answer::json(404, "{\"error\":\"not_found\"}")
    }

    #[tokio::test]
    async fn a_configuration_that_names_another_issuer_is_refused_before_anything_is_asked_of_it() {
        let rig = rig_answering(other_issuer, vec![]).await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(ran.out, "");
        assert_eq!(
            ran.err,
            format!(
                "the issuer at `{}` names another issuer in its configuration, `https://evil.example`: nothing is sent to it\n",
                rig.issuer.url
            )
        );
        assert_eq!(rig.issuer.seen().len(), 1);
        assert!(rig.store().find(&rig.control.url).unwrap().is_none());
    }

    #[tokio::test]
    async fn the_issuers_name_is_compared_exactly_a_trailing_slash_is_another_name() {
        let rig = rig_answering(slashed_issuer, vec![]).await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            format!(
                "the issuer at `{0}` names another issuer in its configuration, `{0}/`: nothing is sent to it\n",
                rig.issuer.url
            )
        );
        assert_eq!(rig.issuer.seen().len(), 1);
    }

    #[tokio::test]
    async fn a_configuration_that_names_no_issuer_is_refused() {
        let rig = rig_answering(nameless, vec![]).await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            "the issuer's configuration answer has no `issuer`\n"
        );
        assert_eq!(rig.issuer.seen().len(), 1);
    }

    #[tokio::test]
    async fn a_configuration_the_issuer_refuses_to_give_is_an_error_not_a_document() {
        let rig = rig_answering(not_found, vec![]).await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            format!(
                "the issuer at `{}/.well-known/openid-configuration` answered 404 to the request for its configuration\n",
                rig.issuer.url
            )
        );
        assert_eq!(rig.issuer.seen().len(), 1);
    }

    #[tokio::test]
    async fn a_refresh_is_not_sent_to_an_issuer_whose_configuration_names_another() {
        let rig = cached_answering(
            other_issuer,
            vec![Answer::json(200, &tokens(3600))],
            NOW_UNIX - 60,
            Some("stale-refresh-token"),
        )
        .await;

        let ran = ctl(
            &["--server", &rig.control.url, "ctl", "whoami"],
            &environment(rig.home.path(), None),
        )
        .await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            format!(
                "the issuer at `{}` names another issuer in its configuration, `https://evil.example`: nothing is sent to it\n",
                rig.issuer.url
            )
        );
        assert_eq!(rig.issuer.seen().len(), 1);
        assert_eq!(rig.tokens_requested(), 0);
    }

    #[tokio::test]
    async fn a_refresh_is_not_sent_when_the_configuration_is_refused() {
        let rig = cached_answering(
            not_found,
            vec![Answer::json(200, &tokens(3600))],
            NOW_UNIX - 60,
            Some("stale-refresh-token"),
        )
        .await;

        let ran = ctl(
            &["--server", &rig.control.url, "ctl", "whoami"],
            &environment(rig.home.path(), None),
        )
        .await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            format!(
                "the issuer at `{}/.well-known/openid-configuration` answered 404 to the request for its configuration\n",
                rig.issuer.url
            )
        );
        assert_eq!(rig.issuer.seen().len(), 1);
        assert_eq!(rig.tokens_requested(), 0);
    }
}

mod lifetime_and_issuer {
    use super::refresh::cached;
    use super::*;

    const EXPIRED: i64 = NOW_UNIX - 60;
    const STALE_REFRESH: &str = "stale-refresh-token";
    const UNAUTHORIZED: &str =
        "{\"title\":\"Unauthorized\",\"status\":401,\"detail\":\"the token is expired\"}";

    fn held(rig: &Rig, expires_at: Option<i64>, issuer: &str) -> Credential {
        let credential = Credential {
            access: Token::new("stale-access-token".to_owned()),
            expires_at_unix: expires_at,
            issuer: issuer.to_owned(),
            refresh: Some(RefreshToken::new(STALE_REFRESH.to_owned())),
        };
        rig.store().put(&rig.control.url, &credential).unwrap();
        credential
    }

    async fn whoami(rig: &Rig) -> Ran {
        ctl(
            &["--server", &rig.control.url, "ctl", "whoami"],
            &environment(rig.home.path(), None),
        )
        .await
    }

    #[tokio::test]
    async fn a_refresh_goes_nowhere_when_the_server_no_longer_names_the_issuer_of_the_login() {
        let rig = cached(
            vec![Answer::json(200, &tokens(3600))],
            EXPIRED,
            Some(STALE_REFRESH),
        )
        .await;
        let before = held(&rig, Some(EXPIRED), "https://old-idp.example");
        let file = std::fs::read(rig.store().path()).unwrap();

        let ran = whoami(&rig).await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(ran.out, "");
        assert_eq!(
            ran.err,
            format!(
                "the login to `{}` was issued by `https://old-idp.example`, which the server no longer names (it names `{}`): run `ostrel ctl login`\n",
                rig.control.url, rig.issuer.url
            )
        );
        assert_eq!(rig.issuer.seen().len(), 0);
        assert_eq!(rig.control.seen().len(), 1);
        assert_eq!(std::fs::read(rig.store().path()).unwrap(), file);
        assert_eq!(rig.store().find(&rig.control.url).unwrap(), Some(before));
    }

    #[tokio::test]
    async fn a_token_answer_without_an_expiry_is_accepted_and_the_login_never_expires() {
        let rig = rig(vec![
            Answer::json(200, &device(Some(5), 600)),
            Answer::json(
                200,
                &format!("{{\"token_type\":\"Bearer\",\"access_token\":\"{ACCESS}\",\"refresh_token\":\"{REFRESH}\"}}"),
            ),
        ])
        .await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
        assert_eq!(ran.out, format!("logged in to {}\n", rig.control.url));
        let login = rig.store().find(&rig.control.url).unwrap().unwrap();
        assert_eq!(login.expires_at_unix, None);
        assert_eq!(login.access.bearer(), ACCESS);
        assert_eq!(
            login.refresh.as_ref().map(RefreshToken::secret),
            Some(REFRESH)
        );
    }

    #[tokio::test]
    async fn a_login_that_names_no_expiry_is_presented_and_never_refreshed_ahead_of_use() {
        let rig = cached(
            vec![Answer::json(200, &tokens(3600))],
            EXPIRED,
            Some(STALE_REFRESH),
        )
        .await;
        held(&rig, None, &rig.issuer.url);

        whoami(&rig).await;

        assert_eq!(rig.issuer.seen().len(), 0);
        let control_seen = rig.control.seen();
        assert_eq!(
            (
                control_seen[0].path.as_str(),
                control_seen[0].authorization.as_deref()
            ),
            ("/api/v1/me", Some("Bearer stale-access-token"))
        );
    }

    #[tokio::test]
    async fn a_refresh_answer_without_an_expiry_stores_the_rotated_refresh_token() {
        let rig = cached(
            vec![Answer::json(
                200,
                "{\"token_type\":\"Bearer\",\"access_token\":\"new-access\",\"refresh_token\":\"rotated-refresh\"}",
            )],
            EXPIRED,
            Some(STALE_REFRESH),
        )
        .await;

        let ran = whoami(&rig).await;

        assert_eq!(ran.err, "");
        let login = rig.store().find(&rig.control.url).unwrap().unwrap();
        assert_eq!(login.access.bearer(), "new-access");
        assert_eq!(login.expires_at_unix, None);
        assert_eq!(
            login.refresh.as_ref().map(RefreshToken::secret),
            Some("rotated-refresh")
        );
        assert_eq!(login.issuer, rig.issuer.url);
    }

    #[tokio::test]
    async fn a_401_to_a_login_that_names_no_expiry_says_to_log_in() {
        let control = ScriptedControl::start(vec![Answer::json(401, UNAUTHORIZED)]).await;
        let issuer = ScriptedControl::start(vec![]).await;
        let rig = Rig {
            issuer,
            control,
            home: tempfile::tempdir().unwrap(),
        };
        held(&rig, None, &rig.issuer.url);

        let ran = whoami(&rig).await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            "Unauthorized (401): the token is expired\nlog in or set `OSTREL_TOKEN` to a token the control plane accepts\n"
        );
        assert_eq!(rig.issuer.seen().len(), 0);
    }
}

mod refused_refresh {
    use super::refresh::cached;
    use super::*;

    const EXPIRED: i64 = NOW_UNIX - 60;
    const STALE_REFRESH: &str = "stale-refresh-token";

    #[tokio::test]
    async fn a_refresh_the_issuer_refuses_says_it_could_not_be_refreshed_whatever_the_code() {
        for code in [
            "invalid_grant",
            "access_denied",
            "expired_token",
            "invalid_client",
            "authorization_pending",
            "slow_down",
            "unknown",
        ] {
            let rig = cached(vec![error(code)], EXPIRED, Some(STALE_REFRESH)).await;
            let before = std::fs::read(rig.store().path()).unwrap();

            let ran = ctl(
                &["--server", &rig.control.url, "ctl", "whoami"],
                &environment(rig.home.path(), None),
            )
            .await;

            assert_eq!(ran.exit, Exit::Failed, "{code}");
            assert_eq!(ran.out, "", "{code}");
            let reported = if matches!(code, "authorization_pending" | "slow_down") {
                "unexpected_answer"
            } else {
                code
            };
            assert_eq!(
                ran.err,
                format!(
                    "the login to `{}` could not be refreshed ({reported}): run `ostrel ctl login`\n",
                    rig.control.url
                ),
                "{code}"
            );
            assert_eq!(std::fs::read(rig.store().path()).unwrap(), before, "{code}");
            assert_eq!(rig.tokens_requested(), 1, "{code}");
            assert_eq!(rig.control.seen().len(), 1, "{code}");
        }
    }
}

mod announcement {
    use super::*;

    #[tokio::test]
    async fn the_person_is_told_which_server_the_token_is_for_and_which_issuer_is_asked_before_the_code()
     {
        let rig = rig(vec![
            Answer::json(200, &device(Some(5), 600)),
            Answer::json(200, &tokens(3600)),
        ])
        .await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Ok);
        assert_eq!(
            ran.err,
            format!(
                "Logging in to {} through {}\nTo log in, open https://idp.example/activate and enter the code WDJB-MJHT\n",
                rig.control.url, rig.issuer.url
            )
        );
    }

    #[tokio::test]
    async fn the_line_comes_before_anything_is_asked_of_the_device_endpoint() {
        let rig = rig(vec![Answer::json(
            400,
            "{\"error\":\"invalid_client\",\"error_description\":\"no such client\"}",
        )])
        .await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            format!(
                "Logging in to {} through {}\nthe issuer refused the device authorization: invalid_client (no such client)\n",
                rig.control.url, rig.issuer.url
            )
        );
    }

    #[tokio::test]
    async fn the_names_are_escaped_like_everything_else_the_terminal_shows() {
        let rig = rig(vec![Answer::json(400, "{\"error\":\"invalid_client\"}")]).await;
        let control = ScriptedControl::start(vec![Answer::json(
            200,
            &format!(
                "{{\"issuer\":\"{}\",\"clientId\":\"ostrel-cli\"}}",
                rig.issuer.url
            ),
        )])
        .await;
        let server = format!("{}/?\u{7f}", control.url);

        let ran = ctl(
            &["--server", &server, "ctl", "login"],
            &environment(rig.home.path(), None),
        )
        .await;

        assert!(
            ran.err
                .starts_with(&format!("Logging in to {}/?\\x7f through ", control.url)),
            "{}",
            ran.err
        );
    }
}

mod scopes {
    use super::*;

    async fn named_by_control(control_answer: String, rest: Vec<Answer>) -> Rig {
        let rig = rig(rest).await;
        let control = ScriptedControl::start(vec![Answer::json(
            200,
            &control_answer.replace("ISSUER", &rig.issuer.url),
        )])
        .await;
        Rig {
            issuer: rig.issuer,
            control,
            home: rig.home,
        }
    }

    fn device_request_body(rig: &Rig) -> String {
        rig.issuer
            .seen()
            .into_iter()
            .find(|seen| seen.path == "/device")
            .expect("a device request")
            .body
    }

    #[tokio::test]
    async fn the_scopes_the_control_plane_names_are_the_scopes_asked_for() {
        let rig = named_by_control(
            "{\"issuer\":\"ISSUER\",\"clientId\":\"ostrel-cli\",\"scopes\":[\"openid\",\"offline_access\"]}"
                .to_owned(),
            vec![
                Answer::json(200, &device(Some(5), 600)),
                Answer::json(200, &tokens(3600)),
            ],
        )
        .await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
        assert_eq!(
            device_request_body(&rig),
            "client_id=ostrel-cli&scope=openid+offline_access"
        );
    }

    #[tokio::test]
    async fn a_control_plane_that_names_no_scopes_is_asked_for_openid() {
        let rig = named_by_control(
            "{\"issuer\":\"ISSUER\",\"clientId\":\"ostrel-cli\"}".to_owned(),
            vec![
                Answer::json(200, &device(Some(5), 600)),
                Answer::json(200, &tokens(3600)),
            ],
        )
        .await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
        assert_eq!(
            device_request_body(&rig),
            "client_id=ostrel-cli&scope=openid"
        );
    }

    #[tokio::test]
    async fn scopes_that_are_not_a_list_of_texts_are_refused() {
        let rig = named_by_control(
            "{\"issuer\":\"ISSUER\",\"clientId\":\"ostrel-cli\",\"scopes\":\"openid\"}".to_owned(),
            vec![],
        )
        .await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            "the issuer's login discovery answer has no `scopes`\n"
        );
        assert_eq!(rig.issuer.seen().len(), 0);
    }
}

mod insecure_endpoints_and_logs {
    use super::refresh::cached_answering;
    use super::*;
    use crate::test_support::logging;

    const EXPIRED: i64 = NOW_UNIX - 60;
    const STALE_REFRESH: &str = "stale-refresh-token";

    fn plain_token_endpoint(url: &str) -> Answer {
        Answer::json(
            200,
            &format!(
                "{{\"issuer\":\"{url}\",\"device_authorization_endpoint\":\"{url}/device\",\"token_endpoint\":\"http://idp.example/token\"}}"
            ),
        )
    }

    const REFUSAL: &str = "the endpoint `http://idp.example/token` is not https and not on this machine: refusing to log in over a connection others can read; give --insecure-http to allow it\n";

    #[tokio::test]
    async fn a_refresh_token_is_not_sent_to_a_token_endpoint_that_others_can_read() {
        let rig = cached_answering(
            plain_token_endpoint,
            vec![Answer::json(200, &tokens(3600))],
            EXPIRED,
            Some(STALE_REFRESH),
        )
        .await;
        let before = std::fs::read(rig.store().path()).unwrap();

        let ran = ctl(
            &["--server", &rig.control.url, "ctl", "whoami"],
            &environment(rig.home.path(), None),
        )
        .await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(ran.out, "");
        assert_eq!(ran.err, REFUSAL);
        assert_eq!(rig.tokens_requested(), 0);
        assert_eq!(rig.issuer.seen().len(), 1);
        assert_eq!(std::fs::read(rig.store().path()).unwrap(), before);
    }

    #[tokio::test]
    async fn a_login_does_not_ask_for_a_device_code_when_the_token_endpoint_is_one_others_can_read()
    {
        let rig = rig_answering(
            plain_token_endpoint,
            vec![Answer::json(200, &device(Some(5), 600))],
        )
        .await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(ran.err, REFUSAL);
        assert_eq!(rig.issuer.seen().len(), 1);
    }

    #[tokio::test]
    async fn no_log_line_holds_a_token_or_a_device_code() {
        let (logs, _guard) = logging();
        tracing::info!("canary");
        let issuer = ScriptedControl::start_with(|url| {
            vec![
                Answer::json(200, &discovery(url)),
                Answer::json(200, &device(Some(5), 600)),
                Answer::json(200, &tokens(3600)),
                Answer::json(200, &discovery(url)),
                Answer::json(
                    400,
                    &format!(
                        "{{\"error\":\"invalid_grant\",\"error_description\":\"{ACCESS} {REFRESH} {DEVICE}\"}}"
                    ),
                ),
            ]
        })
        .await;
        let control = control_of(&issuer.url).await;
        let rig = Rig {
            issuer,
            control,
            home: tempfile::tempdir().unwrap(),
        };
        let first = rig.login().await;
        rig.store()
            .put(
                &rig.control.url,
                &Credential {
                    access: Token::new("stale-access-token".to_owned()),
                    expires_at_unix: Some(EXPIRED),
                    issuer: rig.issuer.url.clone(),
                    refresh: Some(RefreshToken::new(STALE_REFRESH.to_owned())),
                },
            )
            .unwrap();

        let refused = ctl(
            &["--server", &rig.control.url, "ctl", "whoami"],
            &environment(rig.home.path(), None),
        )
        .await;

        assert_eq!(first.exit, Exit::Ok);
        assert_eq!(refused.exit, Exit::Failed);
        assert_eq!(rig.tokens_requested(), 2);
        let logged = logs.text();
        assert!(logged.contains("canary"), "{logged}");
        for secret in [ACCESS, REFRESH, DEVICE, STALE_REFRESH, "stale-access-token"] {
            assert!(!logged.contains(secret), "{secret} in the log");
        }
    }
}

mod grant_answers {
    use super::refresh::cached;
    use super::*;

    const EXPIRED: i64 = NOW_UNIX - 60;
    const STALE_REFRESH: &str = "stale-refresh-token";

    fn issued(token_type: &str) -> String {
        format!(
            "{{\"access_token\":\"{ACCESS}\",\"token_type\":\"{token_type}\",\"expires_in\":60}}"
        )
    }

    #[tokio::test]
    async fn a_token_that_is_not_a_bearer_token_is_refused_without_being_cached() {
        let rig = rig(vec![
            Answer::json(200, &device(Some(5), 600)),
            Answer::json(200, &issued("DPoP")),
        ])
        .await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Failed);
        assert!(
            ran.err
                .ends_with("the issuer issued a `DPoP` token: only Bearer tokens are accepted\n"),
            "{}",
            ran.err
        );
        assert!(!ran.err.contains(ACCESS));
        assert!(!rig.store().path().exists());
    }

    #[tokio::test]
    async fn bearer_is_accepted_in_any_case() {
        for spelling in ["Bearer", "bearer", "BEARER"] {
            let rig = rig(vec![
                Answer::json(200, &device(Some(5), 600)),
                Answer::json(200, &issued(spelling)),
            ])
            .await;

            let ran = rig.login().await;

            assert_eq!(ran.exit, Exit::Ok, "{spelling}: {}", ran.err);
        }
    }

    #[tokio::test]
    async fn a_token_answer_that_names_no_token_type_is_refused() {
        let rig = rig(vec![
            Answer::json(200, &device(Some(5), 600)),
            Answer::json(
                200,
                &format!("{{\"access_token\":\"{ACCESS}\",\"expires_in\":60}}"),
            ),
        ])
        .await;

        let ran = rig.login().await;

        assert!(
            ran.err
                .ends_with("the issuer's token answer has no `token_type`\n"),
            "{}",
            ran.err
        );
        assert!(!rig.store().path().exists());
    }

    #[tokio::test]
    async fn a_refresh_that_issues_another_kind_of_token_is_refused_and_leaves_the_cache() {
        let rig = cached(
            vec![Answer::json(200, &issued("DPoP"))],
            EXPIRED,
            Some(STALE_REFRESH),
        )
        .await;
        let before = std::fs::read(rig.store().path()).unwrap();

        let ran = ctl(
            &["--server", &rig.control.url, "ctl", "whoami"],
            &environment(rig.home.path(), None),
        )
        .await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            "the issuer issued a `DPoP` token: only Bearer tokens are accepted\n"
        );
        assert_eq!(std::fs::read(rig.store().path()).unwrap(), before);
    }

    #[tokio::test]
    async fn an_interval_longer_than_the_life_of_the_code_is_refused_with_what_it_is() {
        let rig = rig(vec![Answer::json(200, &device(Some(601), 600))]).await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Failed);
        assert!(
            ran.err.ends_with(
                "the issuer asks for a wait of 601 s between polls but its device code lives 600 s: the login cannot be completed\n"
            ),
            "{}",
            ran.err
        );
        assert_eq!(ran.slept, Vec::<Duration>::new());
        assert_eq!(rig.tokens_requested(), 0);
    }

    #[tokio::test]
    async fn an_interval_as_long_as_the_life_of_the_code_is_polled_once() {
        let rig = rig(vec![
            Answer::json(200, &device(Some(600), 600)),
            Answer::json(200, &issued("Bearer")),
        ])
        .await;

        let ran = rig.login().await;

        assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
        assert_eq!(ran.slept, vec![Duration::from_secs(600)]);
    }

    #[tokio::test]
    async fn a_login_is_refreshed_from_thirty_seconds_before_it_expires_and_not_before() {
        for (expires_at, refreshed) in [(NOW_UNIX + 30, true), (NOW_UNIX + 31, false)] {
            let rig = cached(
                vec![Answer::json(200, &tokens(3600))],
                expires_at,
                Some(STALE_REFRESH),
            )
            .await;

            let ran = ctl(
                &["--server", &rig.control.url, "ctl", "whoami"],
                &environment(rig.home.path(), None),
            )
            .await;

            assert_eq!(ran.exit, Exit::Ok, "{expires_at}: {}", ran.err);
            assert_eq!(
                rig.tokens_requested(),
                usize::from(refreshed),
                "{expires_at}"
            );
            let presented = if refreshed {
                "Bearer issued-access-token"
            } else {
                "Bearer stale-access-token"
            };
            let control_seen = rig.control.seen();
            assert_eq!(
                control_seen
                    .last()
                    .and_then(|seen| seen.authorization.as_deref()),
                Some(presented),
                "{expires_at}"
            );
        }
    }
}

#[path = "login_pkce_test.rs"]
mod pkce;
#[path = "login_revoke_test.rs"]
mod revoke;
