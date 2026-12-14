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
use crate::test_support::scripted_control::{Answer, ScriptedControl, Seen};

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

const CONTRACT_ROW: &str = "{\"items\":[{\"package\":\"acme.orders.v1\",\"revision\":3,\"contentHash\":\"sha256:abc\",\"pushedBy\":\"alice\",\"pushedAtUnixUs\":1700000000000000,\"forced\":false,\"opCount\":4,\"deprecatedOpCount\":1}]}";

async fn once(arguments: &[&str], answer: Answer) -> (Ran, Vec<Seen>) {
    let control = ScriptedControl::start(vec![answer]).await;
    let mut all = vec!["--server", &control.url, "ctl"];
    all.extend_from_slice(arguments);
    let ran = ctl(&all, &environment(None)).await;
    (ran, control.seen())
}

fn request(seen: &Seen) -> (&str, &str, Option<&str>) {
    (
        seen.method.as_str(),
        seen.path.as_str(),
        seen.query.as_deref(),
    )
}

#[tokio::test]
async fn contracts_list_prints_a_row_per_contract() {
    let (ran, seen) = once(&["contracts", "list"], Answer::json(200, CONTRACT_ROW)).await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(ran.out, "PACKAGE         REVISION  HASH        PUSHED_BY  PUSHED                FORCED  OPS  DEPRECATED
acme.orders.v1  3         sha256:abc  alice      2023-11-14T22:13:20Z  false   4    1
");
    assert_eq!(
        request(&seen[0]),
        ("GET", "/api/v1/contracts", Some("limit=500"))
    );
}

#[tokio::test]
async fn contracts_get_prints_the_latest_revision_member_by_member() {
    let answer = "{\"package\":\"acme.orders.v1\",\"revision\":3,\"pushedAtUnixUs\":1700000000000000,\"ops\":[{\"op\":\"acme.orders.v1/Create\"}]}";
    let (ran, seen) = once(
        &["contracts", "get", "acme.orders.v1"],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "ops             [{\"op\":\"acme.orders.v1/Create\"}]
package         acme.orders.v1
pushedAtUnixUs  2023-11-14T22:13:20Z
revision        3
"
    );
    assert_eq!(
        request(&seen[0]),
        ("GET", "/api/v1/contracts/acme.orders.v1", None)
    );
}

#[tokio::test]
async fn contracts_revisions_lists_the_history_of_one_package() {
    let answer = "{\"items\":[{\"revision\":2,\"contentHash\":\"sha256:old\",\"pushedBy\":\"bob\",\"pushedAtUnixUs\":1700000000000000,\"forced\":true},{\"revision\":3,\"contentHash\":\"sha256:abc\",\"pushedBy\":\"alice\",\"pushedAtUnixUs\":1700000000000000,\"forced\":false}]}";
    let (ran, seen) = once(
        &["contracts", "revisions", "acme.orders.v1"],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "REVISION  HASH        PUSHED_BY  PUSHED                FORCED
2         sha256:old  bob        2023-11-14T22:13:20Z  true
3         sha256:abc  alice      2023-11-14T22:13:20Z  false
"
    );
    assert_eq!(
        request(&seen[0]),
        (
            "GET",
            "/api/v1/contracts/acme.orders.v1/revisions",
            Some("limit=500")
        )
    );
}

#[tokio::test]
async fn contracts_diff_asks_the_diff_of_the_first_revision_against_the_second() {
    let answer = "{\"package\":\"acme.orders.v1\",\"revision\":3,\"against\":2,\"compatible\":true,\"breaking\":[],\"structural\":[{\"element\":\"fields\",\"name\":\"x\",\"change\":\"added\"}]}";
    let (ran, seen) = once(
        &["contracts", "diff", "acme.orders.v1", "3", "2"],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "against     2
breaking    []
compatible  true
package     acme.orders.v1
revision    3
structural  [{\"change\":\"added\",\"element\":\"fields\",\"name\":\"x\"}]
"
    );
    assert_eq!(
        request(&seen[0]),
        (
            "GET",
            "/api/v1/contracts/acme.orders.v1/revisions/3/diff",
            Some("against=2")
        )
    );
}

#[tokio::test]
async fn contracts_delete_deletes_and_prints_what_was_removed() {
    let (ran, seen) = once(
        &["contracts", "delete", "acme.orders.v1"],
        Answer::json(200, "{\"package\":\"acme.orders.v1\",\"revision\":3}"),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "package   acme.orders.v1
revision  3
"
    );
    assert_eq!(
        request(&seen[0]),
        ("DELETE", "/api/v1/contracts/acme.orders.v1", None)
    );
}

#[tokio::test]
async fn contracts_delete_refused_for_an_op_in_use_prints_the_problem() {
    let problem = "{\"title\":\"Conflict\",\"status\":409,\"detail\":\"op acme.orders.v1/Create has a live registration\"}";
    let (ran, _) = once(
        &["contracts", "delete", "acme.orders.v1"],
        Answer::problem(409, problem),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        "Conflict (409): op acme.orders.v1/Create has a live registration\n"
    );
}

#[tokio::test]
async fn an_unconfirmed_delete_leaves_with_the_code_of_its_own() {
    let problem = "{\"type\":\"urn:ostrel:control:unconfirmed\",\"title\":\"Unconfirmed\",\"status\":503,\"detail\":\"the Backend did not answer\"}";
    let (ran, _) = once(
        &["contracts", "delete", "acme.orders.v1"],
        Answer::problem(503, problem),
    )
    .await;

    assert_eq!(ran.exit, Exit::Unconfirmed);
    assert_eq!(ran.exit.code(), 3);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        "Unconfirmed (503): the Backend did not answer\nthe write may have been applied: read the state before repeating it\n"
    );
}

#[tokio::test]
async fn ops_list_prints_a_row_per_op() {
    let answer = "{\"items\":[{\"op\":\"acme.orders.v1/Create\",\"contract\":\"acme.orders.v1\",\"revision\":3,\"pattern\":\"UNARY\",\"deprecated\":false,\"valid\":true,\"liveGroups\":2,\"liveRegistrations\":5}]}";
    let (ran, seen) = once(&["ops", "list"], Answer::json(200, answer)).await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(ran.out, "OP                     CONTRACT        REVISION  PATTERN  DEPRECATED  VALID  GROUPS  REGISTRATIONS
acme.orders.v1/Create  acme.orders.v1  3         UNARY    false       true   2       5
");
    assert_eq!(request(&seen[0]), ("GET", "/api/v1/ops", Some("limit=500")));
}

#[tokio::test]
async fn ops_get_percent_encodes_the_slash_of_the_op_id() {
    let answer = "{\"op\":\"acme.orders.v1/Create\",\"valid\":true,\"groups\":[{\"group\":\"g\",\"liveRegistrations\":1}]}";
    let (ran, seen) = once(
        &["ops", "get", "acme.orders.v1/Create"],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "groups  [{\"group\":\"g\",\"liveRegistrations\":1}]
op      acme.orders.v1/Create
valid   true
"
    );
    assert_eq!(
        request(&seen[0]),
        ("GET", "/api/v1/ops/acme.orders.v1%2FCreate", None)
    );
}
