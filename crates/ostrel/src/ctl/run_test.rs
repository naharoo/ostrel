use super::*;

use std::ffi::OsString;
use std::io;
use std::time::Duration;

use clap::Parser as _;
use ostrel_backend::ManualClock;
use ostrel_config::SecretSource;
use ostrel_gateway_proto::identifiers::Ts;

use crate::cli::{Cli, Command};
use crate::io::Io;
use crate::run::Exit;
use crate::test_support::refusing;
use crate::test_support::scripted_control::{Answer, ScriptedControl, Seen};

const BOUND: Duration = Duration::from_secs(10);
fn clock() -> ManualClock {
    ManualClock::new(Ts::try_from(NOW_UNIX_US).expect("a time"))
}

const NOW_UNIX_US: i64 = 1_700_000_000_000_000;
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
    let exit = tokio::time::timeout(BOUND, run(&cli, args, &mut io, &clock()))
        .await
        .expect("the command ends within the bound");
    Ran {
        exit,
        out: String::from_utf8(out).expect("text"),
        err: String::from_utf8(err).expect("text"),
    }
}

const NODES: &str = "{\"items\":[{\"connections\":3,\"health\":\"alive\",\"nodeId\":\"n1\",\"sessions\":0,\"startedAtUnixUs\":0,\"version\":\"0.1.0\"},{\"nodeId\":\"node-two\",\"startedAtUnixUs\":1700000000000000,\"version\":\"0.1.0\"}]}";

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
NODE      VERSION  STARTED               HEALTH  CONNECTIONS  SESSIONS
n1        0.1.0    1970-01-01T00:00:00Z  alive   3            0
node-two  0.1.0    2023-11-14T22:13:20Z  -       -            -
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
    \"connections\": 3,
    \"health\": \"alive\",
    \"nodeId\": \"n1\",
    \"sessions\": 0,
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
- connections: 3
  health: alive
  nodeId: n1
  sessions: 0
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
    assert_eq!(
        ran.out,
        "NODE  VERSION  STARTED  HEALTH  CONNECTIONS  SESSIONS\n"
    );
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

fn query_of(seen: &Seen) -> Option<&str> {
    seen.query.as_deref()
}

#[tokio::test]
async fn registrations_list_filters_by_op_and_group_and_prints_a_row_each() {
    let answer = "{\"items\":[{\"regId\":\"r_1\",\"clientId\":\"svc-a\",\"nodeId\":\"n1\",\"group\":\"g1\",\"ops\":[\"acme.orders.v1/Create\",\"acme.orders.v1/Get\"],\"capacity\":8,\"advertisedCredits\":6,\"sdk\":\"rust/0.1.0\",\"leaseTtlUs\":90000000,\"leaseExpiresAtUnixUs\":1700000060000000}]}";
    let (ran, seen) = once(
        &[
            "registrations",
            "list",
            "--op",
            "acme.orders.v1/Create",
            "--group",
            "g1",
        ],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(ran.out, "REG  CLIENT  NODE  GROUP  OPS                                       CAPACITY  CREDITS  SDK         LEASE  EXPIRES
r_1  svc-a   n1    g1     acme.orders.v1/Create,acme.orders.v1/Get  8         6        rust/0.1.0  1m30s  2023-11-14T22:14:20Z
");
    assert_eq!(
        request(&seen[0]),
        (
            "GET",
            "/api/v1/registrations",
            Some("op=acme.orders.v1%2FCreate&group=g1&limit=500")
        )
    );
}

#[tokio::test]
async fn registrations_deregister_deletes_the_registration_and_prints_what_was_removed() {
    let answer = "{\"regId\":\"r_1\",\"clientId\":\"svc-a\",\"group\":\"g1\",\"ops\":[\"acme.orders.v1/Create\"]}";
    let (ran, seen) = once(
        &["registrations", "deregister", "r_1"],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "clientId  svc-a
group     g1
ops       [\"acme.orders.v1/Create\"]
regId     r_1
"
    );
    assert_eq!(
        request(&seen[0]),
        ("DELETE", "/api/v1/registrations/r_1", None)
    );
}

#[tokio::test]
async fn calls_list_filters_by_op_state_and_tenant_and_prints_a_row_each() {
    let answer = "{\"items\":[{\"callId\":\"c_1\",\"op\":\"acme.orders.v1/Create\",\"state\":\"COMPLETED\",\"tenant\":\"t1\",\"clientId\":\"svc-a\",\"admittedAtUnixUs\":1700000000000000,\"deadlineUnixUs\":1700000060000000,\"outcome\":{\"code\":\"OK\",\"attempts\":1}},{\"callId\":\"c_2\",\"op\":\"acme.orders.v1/Create\",\"state\":\"RUNNING\",\"tenant\":\"t1\",\"clientId\":\"svc-a\",\"admittedAtUnixUs\":1700000000000000,\"deadlineUnixUs\":1700000060000000}]}";
    let (ran, seen) = once(
        &[
            "calls",
            "list",
            "--op",
            "acme.orders.v1/Create",
            "--state",
            "non_terminal",
            "--tenant",
            "t1",
        ],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(ran.out, "CALL  OP                     STATE      TENANT  CLIENT  ADMITTED              DEADLINE              OUTCOME
c_1   acme.orders.v1/Create  COMPLETED  t1      svc-a   2023-11-14T22:13:20Z  2023-11-14T22:14:20Z  OK
c_2   acme.orders.v1/Create  RUNNING    t1      svc-a   2023-11-14T22:13:20Z  2023-11-14T22:14:20Z  -
");
    assert_eq!(
        request(&seen[0]),
        (
            "GET",
            "/api/v1/calls",
            Some("op=acme.orders.v1%2FCreate&state=NON_TERMINAL&tenant=t1&limit=500")
        )
    );
}

#[tokio::test]
async fn calls_list_without_a_filter_asks_for_none() {
    let (ran, seen) = once(&["calls", "list"], Answer::json(200, "{\"items\":[]}")).await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(query_of(&seen[0]), Some("limit=500"));
}

#[tokio::test]
async fn calls_get_prints_the_record_member_by_member() {
    let answer = "{\"callId\":\"c_1\",\"state\":\"RUNNING\",\"admittedAtUnixUs\":1700000000000000,\"stopGraceUs\":5000000}";
    let (ran, seen) = once(&["calls", "get", "c_1"], Answer::json(200, answer)).await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "admittedAtUnixUs  2023-11-14T22:13:20Z
callId            c_1
state             RUNNING
stopGraceUs       5s
"
    );
    assert_eq!(request(&seen[0]), ("GET", "/api/v1/calls/c_1", None));
}

#[tokio::test]
async fn calls_get_of_an_unknown_call_prints_the_404() {
    let problem = "{\"title\":\"Not Found\",\"status\":404,\"detail\":\"no call `c_9`\"}";
    let (ran, _) = once(&["calls", "get", "c_9"], Answer::problem(404, problem)).await;

    assert_eq!((ran.exit, ran.out.as_str()), (Exit::Failed, ""));
    assert_eq!(ran.err, "Not Found (404): no call `c_9`\n");
}

#[tokio::test]
async fn calls_cancel_posts_the_reason_to_the_cancel_route_of_the_call() {
    let answer =
        "{\"callId\":\"c_1\",\"state\":\"RUNNING\",\"cancelRequested\":true,\"made\":true}";
    let (ran, seen) = once(
        &["calls", "cancel", "c_1", "--reason", "stuck in a loop"],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "callId           c_1
cancelRequested  true
made             true
state            RUNNING
"
    );
    assert_eq!(
        request(&seen[0]),
        ("POST", "/api/v1/calls/c_1:cancel", None)
    );
    assert_eq!(seen[0].content_type.as_deref(), Some("application/json"));
    assert_eq!(seen[0].body, "{\"reason\":\"stuck in a loop\"}");
}

#[tokio::test]
async fn calls_cancel_that_changed_nothing_says_so_in_its_answer() {
    let answer = "{\"callId\":\"c_1\",\"state\":\"COMPLETED\",\"made\":false}";
    let (ran, _) = once(
        &["calls", "cancel", "c_1", "--reason", "r"],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.out, "callId  c_1\nmade    false\nstate   COMPLETED\n");
}

#[tokio::test]
async fn an_unconfirmed_cancel_leaves_with_the_code_of_its_own() {
    let problem = "{\"type\":\"urn:ostrel:control:unconfirmed\",\"title\":\"Unconfirmed\",\"status\":503,\"detail\":\"the Backend did not answer\"}";
    let (ran, _) = once(
        &["calls", "cancel", "c_1", "--reason", "r"],
        Answer::problem(503, problem),
    )
    .await;

    assert_eq!((ran.exit, ran.out.as_str()), (Exit::Unconfirmed, ""));
    assert!(
        ran.err
            .ends_with("the write may have been applied: read the state before repeating it\n"),
        "{}",
        ran.err
    );
}

#[tokio::test]
async fn cancel_bulk_posts_the_filters_it_was_given_and_the_reason() {
    let (ran, seen) = once(
        &[
            "calls",
            "cancel-bulk",
            "--op",
            "acme.orders.v1/Create",
            "--tenant",
            "t1",
            "--state",
            "queued",
            "--client-id",
            "svc-a",
            "--reason",
            "drain",
        ],
        Answer::json(200, "{\"cancelled\":7,\"more\":false}"),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(ran.out, "cancelled  7\nmore       false\n");
    assert_eq!(request(&seen[0]), ("POST", "/api/v1/calls:cancel", None));
    assert_eq!(
        seen[0].body,
        "{\"client_id\":\"svc-a\",\"op\":\"acme.orders.v1/Create\",\"reason\":\"drain\",\"state\":\"QUEUED\",\"tenant\":\"t1\"}"
    );
}

#[tokio::test]
async fn cancel_bulk_that_stopped_at_the_cap_says_more_remain_and_asks_once() {
    let (ran, seen) = once(
        &["calls", "cancel-bulk", "--op", "a.b/C", "--reason", "drain"],
        Answer::json(200, "{\"cancelled\":1000,\"more\":true}"),
    )
    .await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(
        ran.out,
        "cancelled  1000
more       true
"
    );
    assert_eq!(
        ran.err,
        "more calls remain: run the command again, or give --all\n"
    );
    assert_eq!(seen.len(), 1);
}

#[tokio::test]
async fn cancel_bulk_with_all_repeats_until_no_call_remains_and_sums_what_it_cancelled() {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"cancelled\":1000,\"more\":true}"),
        Answer::json(200, "{\"cancelled\":5,\"more\":false}"),
    ])
    .await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "calls",
            "cancel-bulk",
            "--op",
            "a.b/C",
            "--reason",
            "drain",
            "--all",
        ],
        &environment(None),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "cancelled  1005
more       false
"
    );
    let seen = control.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].body, seen[1].body);
}

#[tokio::test]
async fn cancel_bulk_with_all_asks_again_after_one_request_that_cancelled_none_and_says_more_remain()
 {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"cancelled\":0,\"more\":true}"),
        Answer::json(200, "{\"cancelled\":9,\"more\":false}"),
    ])
    .await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "calls",
            "cancel-bulk",
            "--op",
            "a.b/C",
            "--reason",
            "drain",
            "--all",
        ],
        &environment(None),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "cancelled  9
more       false
"
    );
    assert_eq!(control.seen().len(), 2);
}

#[tokio::test]
async fn cancel_bulk_with_all_stops_when_two_requests_running_cancel_none_and_say_more_remain() {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"cancelled\":0,\"more\":true}"),
        Answer::json(200, "{\"cancelled\":0,\"more\":true}"),
        Answer::json(200, "{\"cancelled\":9,\"more\":false}"),
    ])
    .await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "calls",
            "cancel-bulk",
            "--op",
            "a.b/C",
            "--reason",
            "drain",
            "--all",
        ],
        &environment(None),
    )
    .await;

    assert_eq!((ran.exit, ran.out.as_str()), (Exit::Failed, ""));
    assert_eq!(
        ran.err,
        "two requests running cancelled no call and the control plane says more remain: stopping instead of asking again\n"
    );
    assert_eq!(control.seen().len(), 2);
}

#[tokio::test]
async fn cancel_bulk_with_all_that_meets_an_unconfirmed_write_stops_with_its_code() {
    let problem = "{\"type\":\"urn:ostrel:control:unconfirmed\",\"title\":\"Unconfirmed\",\"status\":503,\"detail\":\"x\"}";
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"cancelled\":1000,\"more\":true}"),
        Answer::problem(503, problem),
    ])
    .await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "calls",
            "cancel-bulk",
            "--op",
            "a.b/C",
            "--reason",
            "drain",
            "--all",
        ],
        &environment(None),
    )
    .await;

    assert_eq!((ran.exit, ran.out.as_str()), (Exit::Unconfirmed, ""));
    assert_eq!(
        ran.err,
        "cancelled 1000 calls before it stopped: Unconfirmed (503): x\nthe write may have been applied: read the state before repeating it\n"
    );
    assert_eq!(control.seen().len(), 2);
}

fn cancel_bulk_all(url: &str) -> Vec<String> {
    [
        "--server",
        url,
        "ctl",
        "calls",
        "cancel-bulk",
        "--op",
        "a.b/C",
        "--reason",
        "drain",
        "--all",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[tokio::test]
async fn cancel_bulk_with_all_that_is_refused_after_two_requests_says_the_sum_it_cancelled() {
    let refusal = "{\"type\":\"urn:ostrel:control:forbidden\",\"title\":\"Forbidden\",\"status\":403,\"detail\":\"no\"}";
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"cancelled\":1000,\"more\":true}"),
        Answer::json(200, "{\"cancelled\":400,\"more\":true}"),
        Answer::problem(403, refusal),
    ])
    .await;
    let arguments = cancel_bulk_all(&control.url);
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();

    let ran = ctl(&arguments, &environment(None)).await;

    assert_eq!((ran.exit, ran.out.as_str()), (Exit::Failed, ""));
    assert_eq!(
        ran.err,
        "cancelled 1400 calls before it stopped: Forbidden (403): no\n"
    );
}

#[tokio::test]
async fn cancel_bulk_with_all_that_makes_no_progress_after_cancelling_says_the_sum_it_cancelled() {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"cancelled\":1000,\"more\":true}"),
        Answer::json(200, "{\"cancelled\":0,\"more\":true}"),
        Answer::json(200, "{\"cancelled\":0,\"more\":true}"),
    ])
    .await;
    let arguments = cancel_bulk_all(&control.url);
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();

    let ran = ctl(&arguments, &environment(None)).await;

    assert_eq!((ran.exit, ran.out.as_str()), (Exit::Failed, ""));
    assert_eq!(
        ran.err,
        "cancelled 1000 calls before it stopped: two requests running cancelled no call and the control plane says more remain: stopping instead of asking again\n"
    );
    assert_eq!(control.seen().len(), 3);
}

#[tokio::test]
async fn cancel_bulk_with_all_whose_answer_turns_malformed_after_cancelling_says_the_sum_it_cancelled()
 {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"cancelled\":1000,\"more\":true}"),
        Answer::json(200, "{\"cancelled\":\"many\",\"more\":true}"),
    ])
    .await;
    let arguments = cancel_bulk_all(&control.url);
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();

    let ran = ctl(&arguments, &environment(None)).await;

    assert_eq!((ran.exit, ran.out.as_str()), (Exit::Failed, ""));
    assert_eq!(
        ran.err,
        "cancelled 1000 calls before it stopped: the control plane answered 200: {\"cancelled\":\"many\",\"more\":true}\n"
    );
    assert_eq!(control.seen().len(), 2);
}

#[tokio::test]
async fn cancel_bulk_with_all_whose_first_request_fails_says_nothing_of_a_count() {
    let refusal = "{\"type\":\"urn:ostrel:control:forbidden\",\"title\":\"Forbidden\",\"status\":403,\"detail\":\"no\"}";
    let control = ScriptedControl::start(vec![Answer::problem(403, refusal)]).await;
    let arguments = cancel_bulk_all(&control.url);
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();

    let ran = ctl(&arguments, &environment(None)).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(!ran.err.contains("cancelled"), "{}", ran.err);
}

#[tokio::test]
async fn cancel_bulk_without_a_filter_is_refused_before_any_request() {
    let control = ScriptedControl::start(vec![]).await;

    let ran = ctl(
        &[
            "--server",
            &control.url,
            "ctl",
            "calls",
            "cancel-bulk",
            "--reason",
            "drain",
        ],
        &environment(None),
    )
    .await;

    assert_eq!((ran.exit, ran.out.as_str()), (Exit::Failed, ""));
    assert_eq!(
        ran.err,
        "cancel-bulk needs at least one filter: --op, --client-id, --tenant or --state\n"
    );
    assert_eq!(control.seen().len(), 0);
}

#[tokio::test]
async fn dedup_get_asks_for_the_record_of_the_three_parts_of_its_key() {
    let answer =
        "{\"callId\":\"c_1\",\"state\":\"IN_FLIGHT\",\"admittedAtUnixUs\":1700000000000000}";
    let (ran, seen) = once(
        &[
            "dedup", "get", "--op", "a.b/C", "--scope", "s 1", "--key", "k",
        ],
        Answer::json(200, answer),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "admittedAtUnixUs  2023-11-14T22:13:20Z
callId            c_1
state             IN_FLIGHT
"
    );
    assert_eq!(
        request(&seen[0]),
        ("GET", "/api/v1/dedup", Some("op=a.b%2FC&scope=s+1&key=k"))
    );
}

#[tokio::test]
async fn dedup_get_with_no_record_prints_the_404() {
    let problem = "{\"title\":\"Not Found\",\"status\":404,\"detail\":\"no dedup record\"}";
    let (ran, _) = once(
        &["dedup", "get", "--op", "a", "--scope", "s", "--key", "k"],
        Answer::problem(404, problem),
    )
    .await;

    assert_eq!(
        (ran.exit, ran.err.as_str()),
        (Exit::Failed, "Not Found (404): no dedup record\n")
    );
}

const AUDIT: &str = "{\"items\":[{\"atUnixUs\":1700000000000000,\"actor\":{\"subject\":\"alice\"},\"action\":\"call.cancelled\",\"target\":\"c_1\",\"outcome\":\"allowed\"},{\"atUnixUs\":1700000060000000,\"actor\":{\"subject\":\"bob\"},\"action\":\"contract.deleted\",\"target\":\"acme.orders.v1\",\"outcome\":\"denied\"}]}";

#[tokio::test]
async fn audit_list_since_an_hour_asks_the_microseconds_an_hour_before_now() {
    let (ran, seen) = once(
        &["audit", "list", "--since", "1h"],
        Answer::json(200, AUDIT),
    )
    .await;

    assert_eq!((ran.exit, ran.err.as_str()), (Exit::Ok, ""));
    assert_eq!(
        ran.out,
        "TIME                  ACTOR  ACTION            TARGET          OUTCOME
2023-11-14T22:13:20Z  alice  call.cancelled    c_1             allowed
2023-11-14T22:14:20Z  bob    contract.deleted  acme.orders.v1  denied
"
    );
    assert_eq!(
        request(&seen[0]),
        (
            "GET",
            "/api/v1/audit",
            Some("since=1699996400000000&limit=500")
        )
    );
}

#[tokio::test]
async fn audit_list_without_since_asks_for_all_of_it() {
    let (ran, seen) = once(&["audit", "list"], Answer::json(200, "{\"items\":[]}")).await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(query_of(&seen[0]), Some("limit=500"));
}

#[tokio::test]
async fn audit_list_since_longer_ago_than_the_epoch_asks_from_the_epoch() {
    let (_, seen) = once(
        &["audit", "list", "--since", "30000d"],
        Answer::json(200, "{\"items\":[]}"),
    )
    .await;

    assert_eq!(query_of(&seen[0]), Some("since=0&limit=500"));
}

#[tokio::test]
async fn audit_list_of_a_node_that_keeps_no_records_prints_the_503() {
    let problem = "{\"type\":\"urn:ostrel:control:unavailable\",\"title\":\"Service Unavailable\",\"status\":503,\"detail\":\"this node keeps no audit records in the Backend\"}";
    let (ran, _) = once(&["audit", "list"], Answer::problem(503, problem)).await;

    assert_eq!((ran.exit, ran.out.as_str()), (Exit::Failed, ""));
    assert_eq!(
        ran.err,
        "Service Unavailable (503): this node keeps no audit records in the Backend\n"
    );
}

mod session {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use super::*;
    use crate::credentials::{Credential, CredentialStore};
    use crate::token::Token;

    const ME: &str =
        "{\"role\":\"operator\",\"roles\":[\"viewer\",\"operator\"],\"subject\":\"alice\"}";
    const CACHED: &str = "cached-access-token";
    const REFRESH: &str = "cached-refresh-token";

    /// An environment with a home for the cache and, when asked, the token of the environment.
    fn with_home(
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

    fn store_in(home: &Path) -> CredentialStore {
        CredentialStore::in_environment(&with_home(home, None)).unwrap()
    }

    fn login(home: &Path, server: &str, expires_at_unix: i64) -> CredentialStore {
        let store = store_in(home);
        store
            .put(
                server,
                &Credential {
                    access: Token::new(CACHED.to_owned()),
                    expires_at_unix: Some(expires_at_unix),
                    issuer: "https://idp.example".to_owned(),
                    refresh: Some(crate::credentials::RefreshToken::new(REFRESH.to_owned())),
                },
            )
            .unwrap();
        store
    }

    /// A login that holds no refresh token, so that logging out of it has nothing to revoke at the issuer.
    fn access_only(home: &Path, server: &str) -> CredentialStore {
        let store = store_in(home);
        store
            .put(
                server,
                &Credential {
                    access: Token::new(CACHED.to_owned()),
                    expires_at_unix: Some(LATER),
                    issuer: "https://idp.example".to_owned(),
                    refresh: None,
                },
            )
            .unwrap();
        store
    }

    const LATER: i64 = NOW_UNIX_US / 1_000_000 + 60;
    const EARLIER: i64 = NOW_UNIX_US / 1_000_000 - 60;

    #[tokio::test]
    async fn whoami_asks_who_the_environment_token_is_and_says_it_came_from_the_environment() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start(vec![Answer::json(200, ME)]).await;

        let ran = ctl(
            &["--server", &control.url, "ctl", "whoami"],
            &with_home(home.path(), Some("env-token")),
        )
        .await;

        assert_eq!(ran.exit, Exit::Ok);
        assert_eq!(ran.err, "");
        assert_eq!(
            ran.out,
            "\
role         operator
roles        [\"viewer\",\"operator\"]
subject      alice
tokenSource  environment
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
            ("GET", "/api/v1/me", None, Some("Bearer env-token"))
        );
    }

    #[tokio::test]
    async fn whoami_presents_the_cached_login_when_the_environment_has_none() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start(vec![Answer::json(200, ME)]).await;
        login(home.path(), &control.url, LATER);

        let ran = ctl(
            &[
                "--server",
                &control.url,
                "ctl",
                "--output",
                "json",
                "whoami",
            ],
            &with_home(home.path(), None),
        )
        .await;

        assert_eq!(ran.exit, Exit::Ok);
        assert_eq!(
            ran.out,
            "\
{
  \"role\": \"operator\",
  \"roles\": [
    \"viewer\",
    \"operator\"
  ],
  \"subject\": \"alice\",
  \"tokenSource\": \"cache\"
}
"
        );
        assert_eq!(
            control.seen()[0].authorization.as_deref(),
            Some("Bearer cached-access-token")
        );
    }

    #[tokio::test]
    async fn the_environment_token_wins_over_a_cached_login() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start(vec![Answer::json(200, ME)]).await;
        login(home.path(), &control.url, LATER);

        let ran = ctl(
            &[
                "--server",
                &control.url,
                "ctl",
                "--output",
                "yaml",
                "whoami",
            ],
            &with_home(home.path(), Some("env-token")),
        )
        .await;

        assert_eq!(ran.exit, Exit::Ok);
        assert!(
            ran.out.ends_with("tokenSource: environment\n"),
            "{}",
            ran.out
        );
        assert_eq!(
            control.seen()[0].authorization.as_deref(),
            Some("Bearer env-token")
        );
    }

    #[tokio::test]
    async fn a_login_of_another_control_plane_is_not_presented() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start(vec![]).await;
        login(home.path(), "http://elsewhere.example", LATER);

        let ran = ctl(
            &["--server", &control.url, "ctl", "whoami"],
            &with_home(home.path(), None),
        )
        .await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(ran.err, "no bearer token: log in or set `OSTREL_TOKEN`\n");
        assert_eq!(control.seen().len(), 0);
    }

    #[tokio::test]
    async fn an_expired_login_without_a_refresh_token_says_to_log_in_again_and_asks_nothing() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start(vec![]).await;
        store_in(home.path())
            .put(
                &control.url,
                &Credential {
                    access: Token::new(CACHED.to_owned()),
                    expires_at_unix: Some(EARLIER),
                    issuer: "https://idp.example".to_owned(),
                    refresh: None,
                },
            )
            .unwrap();

        let ran = ctl(
            &["--server", &control.url, "ctl", "whoami"],
            &with_home(home.path(), None),
        )
        .await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(ran.out, "");
        assert_eq!(
            ran.err,
            format!(
                "the login to `{}` has expired: run `ostrel ctl login`\n",
                control.url
            )
        );
        assert_eq!(control.seen().len(), 0);
    }

    #[tokio::test]
    async fn logout_forgets_the_server_and_keeps_the_others_without_a_request() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start(vec![]).await;
        access_only(home.path(), &control.url);
        let store = access_only(home.path(), "http://elsewhere.example");

        let ran = ctl(
            &["--server", &control.url, "ctl", "logout"],
            &with_home(home.path(), None),
        )
        .await;

        assert_eq!(
            (ran.exit, ran.out.as_str(), ran.err.as_str()),
            (Exit::Ok, "", "")
        );
        assert!(store.find(&control.url).unwrap().is_none());
        assert!(store.find("http://elsewhere.example").unwrap().is_some());
        assert_eq!(control.seen().len(), 0);
    }

    #[tokio::test]
    async fn logout_removes_the_file_with_the_last_login() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start(vec![]).await;
        let store = access_only(home.path(), &control.url);

        let ran = ctl(
            &["--server", &format!("{}/", control.url), "ctl", "logout"],
            &with_home(home.path(), None),
        )
        .await;

        assert_eq!(ran.exit, Exit::Ok);
        assert!(!store.path().exists());
    }

    #[tokio::test]
    async fn logout_with_no_login_succeeds_silently() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start(vec![]).await;

        let ran = ctl(
            &["--server", &control.url, "ctl", "logout"],
            &with_home(home.path(), None),
        )
        .await;

        assert_eq!(
            (ran.exit, ran.out.as_str(), ran.err.as_str()),
            (Exit::Ok, "", "")
        );
        assert!(!store_in(home.path()).path().exists());
    }

    #[tokio::test]
    async fn logout_names_no_control_plane_when_none_is_given() {
        let home = tempfile::tempdir().unwrap();

        let ran = ctl(&["ctl", "logout"], &with_home(home.path(), None)).await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            "no control plane is named: give --server or set OSTREL_CONTROL_URL\n"
        );
    }

    #[tokio::test]
    async fn logout_with_no_home_says_where_the_file_would_be() {
        let ran = ctl(
            &["--server", "http://127.0.0.1:1", "ctl", "logout"],
            &|_| None,
        )
        .await;

        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            "no place for the credentials: set `XDG_CONFIG_HOME` or `HOME`\n"
        );
    }

    #[tokio::test]
    async fn logout_refuses_a_file_others_can_read_and_leaves_it() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start(vec![]).await;
        let store = access_only(home.path(), &control.url);
        std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o644)).unwrap();

        let ran = ctl(
            &["--server", &control.url, "ctl", "logout"],
            &with_home(home.path(), None),
        )
        .await;

        let path = store.path().display();
        assert_eq!(ran.exit, Exit::Failed);
        assert_eq!(
            ran.err,
            format!(
                "the credentials file `{path}` is accessible to others (mode 0644): run `chmod 600 {path}`\n"
            )
        );
        assert!(store.path().exists());
    }

    #[tokio::test]
    async fn no_output_holds_a_token_the_cache_or_the_environment_carried() {
        let home = tempfile::tempdir().unwrap();
        let control = ScriptedControl::start((0..6).map(|_| Answer::json(200, ME)).collect()).await;
        login(home.path(), &control.url, LATER);
        let mut shown = String::new();

        for token in [Some("env-token-secret"), None] {
            for output in ["table", "json", "yaml"] {
                let ran = ctl(
                    &[
                        "--server",
                        &control.url,
                        "ctl",
                        "--output",
                        output,
                        "whoami",
                    ],
                    &with_home(home.path(), token),
                )
                .await;
                shown.push_str(&ran.out);
                shown.push_str(&ran.err);
            }
        }

        for secret in ["env-token-secret", CACHED, REFRESH] {
            assert!(!shown.contains(secret), "{secret} was shown");
        }
        assert!(shown.contains("alice"));
    }
}

#[tokio::test]
async fn a_server_on_plain_http_to_another_machine_is_refused_before_any_request() {
    let ran = ctl(
        &[
            "--server",
            "http://ostrel.prod:7790",
            "ctl",
            "nodes",
            "list",
        ],
        &environment(None),
    )
    .await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        "the server `http://ostrel.prod:7790` is not https and not on this machine: refusing to send the token over a connection others can read; give --insecure-http to allow it\n"
    );
}
