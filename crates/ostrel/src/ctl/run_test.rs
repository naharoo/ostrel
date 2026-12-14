use super::*;

use std::ffi::OsString;
use std::io;
use std::time::Duration;

use clap::Parser as _;
use ostrel_config::SecretSource;

use crate::cli::{Cli, Command};
use crate::io::Io;
use crate::run::Exit;
use crate::test_support::refusing;
use crate::test_support::scripted_control::{Answer, ScriptedControl};

const BOUND: Duration = Duration::from_secs(10);
const TOKEN: &str = "the-secret-token";

struct Ran {
    exit: Exit,
    out: String,
    err: String,
}

fn environment(server: Option<String>) -> impl Fn(&str) -> Option<OsString> {
    move |name| match name {
        "OSTREL_TOKEN" => Some(OsString::from(TOKEN)),
        "OSTREL_CONTROL_URL" => server.clone().map(OsString::from),
        _ => None,
    }
}

async fn ctl(arguments: &[&str], env: &dyn Fn(&str) -> Option<OsString>) -> Ran {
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
    let exit = tokio::time::timeout(BOUND, run(&cli, args, &mut io))
        .await
        .expect("the command ends within the bound");
    Ran {
        exit,
        out: String::from_utf8(out).expect("text"),
        err: String::from_utf8(err).expect("text"),
    }
}

const NODES: &str = "{\"items\":[{\"nodeId\":\"n1\",\"startedAtUnixUs\":0,\"version\":\"0.1.0\"},{\"nodeId\":\"node-two\",\"startedAtUnixUs\":1700000000000000,\"version\":\"0.1.0\"}]}";

#[tokio::test]
async fn nodes_list_asks_the_nodes_route_and_prints_a_table() {
    let control = ScriptedControl::start(vec![Answer::json(200, NODES)]).await;

    let ran = ctl(
        &["--server", &control.url, "ctl", "nodes", "list"],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.err, "");
    assert_eq!(
        ran.out,
        "\
NODE      VERSION  STARTED
n1        0.1.0    1970-01-01T00:00:00Z
node-two  0.1.0    2023-11-14T22:13:20Z
"
    );
    let seen = control.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        (
            seen[0].method.as_str(),
            seen[0].path.as_str(),
            seen[0].query.as_deref(),
            seen[0].authorization.as_deref()
        ),
        (
            "GET",
            "/api/v1/nodes",
            Some("limit=500"),
            Some("Bearer the-secret-token")
        )
    );
}

#[tokio::test]
async fn nodes_list_as_json_is_the_items_of_the_answer_as_one_array() {
    let control = ScriptedControl::start(vec![Answer::json(200, NODES)]).await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "--output",
            "json",
            "nodes",
            "list",
        ],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(
        ran.out,
        "\
[
  {
    \"nodeId\": \"n1\",
    \"startedAtUnixUs\": 0,
    \"version\": \"0.1.0\"
  },
  {
    \"nodeId\": \"node-two\",
    \"startedAtUnixUs\": 1700000000000000,
    \"version\": \"0.1.0\"
  }
]
"
    );
}

#[tokio::test]
async fn nodes_list_as_yaml_is_the_same_document_in_yaml() {
    let control = ScriptedControl::start(vec![Answer::json(200, NODES)]).await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "--output",
            "yaml",
            "nodes",
            "list",
        ],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(
        ran.out,
        "\
- nodeId: n1
  startedAtUnixUs: 0
  version: \"0.1.0\"
- nodeId: node-two
  startedAtUnixUs: 1700000000000000
  version: \"0.1.0\"
"
    );
}

#[tokio::test]
async fn nodes_list_with_a_limit_asks_one_page_of_that_size() {
    let control =
        ScriptedControl::start(vec![Answer::json(200, "{\"items\":[],\"next\":\"c\"}")]).await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "nodes",
            "list",
            "--limit",
            "2",
        ],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.out, "NODE  VERSION  STARTED\n");
    assert_eq!(control.seen()[0].query.as_deref(), Some("limit=2"));
}

const CONFIG: &str = "{\"config\":{\"cluster\":{\"name\":\"c\"}},\"hash\":\"sha256:ab\"}";

#[tokio::test]
async fn config_get_in_a_table_prints_the_canonical_document_as_served() {
    let control = ScriptedControl::start(vec![Answer::json(200, CONFIG)]).await;

    let ran = ctl(
        &["--server", &control.url, "ctl", "config", "get"],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.out, format!("{CONFIG}\n"));
    let seen = control.seen();
    assert_eq!(
        (
            seen[0].method.as_str(),
            seen[0].path.as_str(),
            seen[0].query.as_deref()
        ),
        ("GET", "/api/v1/config", None)
    );
}

#[tokio::test]
async fn config_get_as_json_is_the_answer_unchanged() {
    let control = ScriptedControl::start(vec![Answer::json(200, CONFIG)]).await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "--output",
            "json",
            "config",
            "get",
        ],
        &environment(None),
    )
    .await;

    assert_eq!(
        ran.out,
        "{\n  \"config\": {\n    \"cluster\": {\n      \"name\": \"c\"\n    }\n  },\n  \"hash\": \"sha256:ab\"\n}\n"
    );
}

#[tokio::test]
async fn config_get_as_yaml_is_the_answer_in_yaml() {
    let control = ScriptedControl::start(vec![Answer::json(200, CONFIG)]).await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "--output",
            "yaml",
            "config",
            "get",
        ],
        &environment(None),
    )
    .await;

    assert_eq!(
        ran.out,
        "config:\n  cluster:\n    name: c\nhash: \"sha256:ab\"\n"
    );
}

#[tokio::test]
async fn the_server_is_read_from_the_environment_when_no_flag_names_one() {
    let control = ScriptedControl::start(vec![Answer::json(200, CONFIG)]).await;

    let ran = ctl(
        &["ctl", "config", "get"],
        &environment(Some(control.url.clone())),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(control.seen().len(), 1);
}

#[tokio::test]
async fn the_server_flag_wins_over_the_environment() {
    let flagged = ScriptedControl::start(vec![Answer::json(200, CONFIG)]).await;
    let ignored = ScriptedControl::start(vec![]).await;

    let ran = ctl(
        &["--server", &flagged.url, "ctl", "config", "get"],
        &environment(Some(ignored.url.clone())),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!((flagged.seen().len(), ignored.seen().len()), (1, 0));
}

#[tokio::test]
async fn no_server_at_all_is_refused_before_any_request() {
    let ran = ctl(&["ctl", "nodes", "list"], &environment(None)).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        "no control plane is named: give --server or set OSTREL_CONTROL_URL\n"
    );
}

#[tokio::test]
async fn no_token_is_refused_before_any_request() {
    let control = ScriptedControl::start(vec![]).await;

    let ran = ctl(&["--server", &control.url, "ctl", "nodes", "list"], &|_| {
        None
    })
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(ran.err, "no bearer token: log in or set `OSTREL_TOKEN`\n");
    assert_eq!(control.seen().len(), 0);
}

#[tokio::test]
async fn a_server_that_is_not_an_http_url_is_refused_by_name_and_without_the_token() {
    let ran = ctl(
        &["--server", "ftp://host", "ctl", "nodes", "list"],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        "the server `ftp://host` is not an http or https URL\n"
    );
    assert!(!ran.err.contains(TOKEN));
}

#[tokio::test]
async fn a_control_plane_that_is_not_there_is_named_and_the_token_is_not() {
    let (_held, address) = refusing();
    let server = format!("http://{address}");

    let ran = ctl(
        &["--server", &server, "ctl", "nodes", "list"],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        format!("the control plane at `{server}/api/v1/nodes` cannot be reached\n")
    );
    assert!(!ran.err.contains(TOKEN));
}

#[tokio::test]
async fn a_problem_goes_to_the_error_stream_with_its_title_status_and_detail() {
    let control = ScriptedControl::start(vec![Answer::problem(
        403,
        "{\"title\":\"Forbidden\",\"status\":403,\"detail\":\"this needs the admin role\"}",
    )])
    .await;

    let ran = ctl(
        &["--server", &control.url, "ctl", "config", "get"],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(ran.err, "Forbidden (403): this needs the admin role\n");
}

#[tokio::test]
async fn a_401_says_to_log_in_or_set_the_variable() {
    let control = ScriptedControl::start(vec![Answer::problem(
        401,
        "{\"title\":\"Unauthorized\",\"status\":401,\"detail\":\"the token is expired\"}",
    )])
    .await;

    let ran = ctl(
        &["--server", &control.url, "ctl", "nodes", "list"],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        "Unauthorized (401): the token is expired\nlog in or set `OSTREL_TOKEN` to a token the control plane accepts\n"
    );
}
