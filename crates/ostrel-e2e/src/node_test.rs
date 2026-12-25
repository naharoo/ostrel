use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tokio::io::AsyncWriteExt as _;
use tokio::process::{Child, Command};

use super::*;
use crate::wait::{Alarms, until};

#[tokio::test]
async fn logs_hold_every_line_a_stream_wrote_in_order() {
    let logs = Logs::default();
    let (mut writer, reader) = tokio::io::duplex(1024);
    logs.collect_from(reader);

    writer
        .write_all(b"first\nsecond\n")
        .await
        .expect("the pipe takes bytes");
    drop(writer);
    let lines = until("both lines collected", GRACE, || async {
        let lines = logs.lines();
        (lines.len() == 2).then_some(lines)
    })
    .await;

    assert_eq!(lines, Ok(vec!["first".to_owned(), "second".to_owned()]));
}

#[tokio::test]
async fn logs_collect_from_two_streams_into_one_list() {
    let logs = Logs::default();
    let (mut out, out_reader) = tokio::io::duplex(1024);
    let (mut err, err_reader) = tokio::io::duplex(1024);
    logs.collect_from(out_reader);
    logs.collect_from(err_reader);

    out.write_all(b"from out\n")
        .await
        .expect("the pipe takes bytes");
    err.write_all(b"from err\n")
        .await
        .expect("the pipe takes bytes");
    let mut lines = until("both lines collected", GRACE, || async {
        let lines = logs.lines();
        (lines.len() == 2).then_some(lines)
    })
    .await
    .expect("both streams are read");

    lines.sort();
    assert_eq!(lines, ["from err", "from out"]);
}

#[tokio::test]
async fn logs_are_complete_once_every_stream_ended_without_waiting_for_the_collector() {
    let logs = Logs::default();
    let (mut writer, reader) = tokio::io::duplex(1024);
    logs.collect_from(reader);
    writer
        .write_all(b"last words\n")
        .await
        .expect("the pipe takes bytes");
    drop(writer);

    let completed = logs.completed(GRACE).await;

    assert_eq!(completed, Ok(()));
    assert_eq!(logs.lines(), ["last words"]);
}

#[tokio::test(start_paused = true)]
async fn logs_are_not_complete_while_a_stream_is_open() {
    let logs = Logs::default();
    let (_writer, reader) = tokio::io::duplex(1024);
    logs.collect_from(reader);
    let within = Duration::from_millis(100);

    let completed = logs.completed(within).await;

    assert_eq!(
        completed,
        Err(Stalled {
            what: "the output of the process ending",
            within
        })
    );
}

#[tokio::test(start_paused = true)]
async fn logs_that_did_not_end_in_time_are_incomplete_again_for_the_next_call_until_the_stream_ends()
 {
    let logs = Logs::default();
    let (writer, reader) = tokio::io::duplex(1024);
    logs.collect_from(reader);
    let within = Duration::from_millis(100);
    let stall = Err(Stalled {
        what: "the output of the process ending",
        within,
    });

    let first = logs.completed(within).await;
    let second = logs.completed(within).await;
    drop(writer);
    let third = logs.completed(GRACE).await;
    let fourth = logs.completed(within).await;

    assert_eq!((first, second), (stall.clone(), stall));
    assert_eq!((third, fourth), (Ok(()), Ok(())));
}

async fn exit_status_of(command: &str) -> ExitStatus {
    Command::new("sh")
        .arg("-c")
        .arg(command)
        .status()
        .await
        .expect("sh runs")
}

#[tokio::test(start_paused = true)]
async fn output_that_did_not_end_after_an_exit_reports_the_status_and_the_lines_so_far() {
    let logs = Logs::default();
    let (mut writer, reader) = tokio::io::duplex(1024);
    logs.collect_from(reader);
    writer
        .write_all(b"so far\n")
        .await
        .expect("the pipe takes bytes");
    until("the line being collected", GRACE, || async {
        (logs.lines() == ["so far"]).then_some(())
    })
    .await
    .expect("the line is collected");
    let status = exit_status_of("exit 3").await;
    let within = Duration::from_millis(100);

    let completed = logs.completed_after_exit(status, within).await;

    assert_eq!(
        completed,
        Err(OutputStalled {
            stalled: Stalled {
                what: "the output of the process ending",
                within
            },
            status,
            output: "so far".to_owned(),
        })
    );
    drop(writer);
    assert_eq!(logs.completed_after_exit(status, GRACE).await, Ok(status));
}

#[tokio::test]
async fn the_message_of_a_stalled_output_names_the_wait_the_status_and_the_lines_so_far() {
    let status = exit_status_of("exit 3").await;
    let stalled = OutputStalled {
        stalled: Stalled {
            what: "the output of the process ending",
            within: Duration::from_millis(100),
        },
        status,
        output: "first\nlast".to_owned(),
    };

    assert_eq!(
        stalled.to_string(),
        format!(
            "{}: the process exited with {status} and printed so far: first\nlast",
            stalled.stalled
        )
    );
}

#[tokio::test]
async fn a_node_that_exited_reports_every_line_it_printed_before_it_exited() {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg("echo first; echo last >&2; exit 3")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("sh starts");
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let mut node = node_around(NOTHING_LISTENS, child);
    node.logs.collect_from(stdout);
    node.logs.collect_from(stderr);
    node.child().wait().await.expect("sh exits");

    let exited = node.exited_while_starting().await;

    let Ok(Some(StartError::Exited { status, output })) = exited else {
        panic!("the node did not report its exit: {exited:?}");
    };
    assert_eq!(status.code(), Some(3));
    let mut lines: Vec<&str> = output.lines().collect();
    lines.sort_unstable();
    assert_eq!(lines, ["first", "last"]);
}

#[tokio::test]
async fn a_node_that_still_runs_has_not_exited_while_starting() {
    let mut node = running_node(NOTHING_LISTENS);

    let exited = node.exited_while_starting().await;

    assert!(matches!(exited, Ok(None)), "{exited:?}");
}

fn node_around(ops: u16, child: Child) -> Node {
    Node {
        child: Mutex::new(child),
        ports: Ports { ops, ..Ports::ANY },
        logs: Logs::default(),
        config_path: PathBuf::new(),
        http: reqwest::Client::new(),
        redis_relay: None,
        launch_token: uuid::Uuid::now_v7().to_string(),
    }
}

#[tokio::test]
async fn a_running_node_has_the_pid_of_its_process() {
    let child = Command::new("sleep")
        .arg("30")
        .kill_on_drop(true)
        .spawn()
        .expect("sleep starts");
    let expected = child.id();
    let node = node_around(NOTHING_LISTENS, child);

    assert_eq!(node.pid(), expected);
    assert!(expected.is_some());
}

#[tokio::test]
async fn a_node_that_exited_has_no_pid_although_nobody_waited_for_its_exit() {
    let child = Command::new("true")
        .kill_on_drop(true)
        .spawn()
        .expect("true starts");
    let node = node_around(NOTHING_LISTENS, child);

    let gone = until("the node having no pid", GRACE, || async {
        node.pid().is_none().then_some(())
    })
    .await;

    assert_eq!(gone, Ok(()));
}

#[tokio::test]
async fn a_node_binary_that_does_not_exist_cannot_be_started() {
    let dir = std::env::temp_dir();
    let launch = Launch {
        binary: dir.join("there-is-no-such-ostrel"),
        dir,
        cluster_name: "e2e-test".to_owned(),
        backend_url: "redis://127.0.0.1:1".to_owned(),
        control_issuer: "http://127.0.0.1:1".to_owned(),
        control_jwks_uri: "http://127.0.0.1:1/jwks".to_owned(),
        timing: Timing::default(),
        extra: Extra::default(),
    };

    let started = Node::start(&launch, "redis://127.0.0.1:1").await;

    assert!(
        matches!(started, Err(StartError::Spawn(ref why)) if why.kind() == std::io::ErrorKind::NotFound),
        "{:?}",
        started.err()
    );
}

/// Answers every request on a port of its own with 200, as another node's ops port does once it is ready,
/// and says which port that is.
async fn foreign_ready_server() -> u16 {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("a port is free");
    let port = listener.local_addr().expect("an address").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _peer)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = [0_u8; 1024];
                drop(tokio::io::AsyncReadExt::read(&mut stream, &mut request).await);
                drop(
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        )
                        .await,
                );
            });
        }
    });
    port
}

/// A port nothing listens on: the one the system keeps for a service no machine of these tests runs.
const NOTHING_LISTENS: u16 = 1;

fn running_node(ops: u16) -> Node {
    node_around(
        ops,
        Command::new("sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()
            .expect("sleep starts"),
    )
}

#[tokio::test]
async fn a_node_is_not_ready_when_another_process_answers_readyz_on_its_ops_port_and_it_has_not_said_it_is()
 {
    let node = running_node(foreign_ready_server().await);

    assert_eq!(node.ready_status().await, Ok(Some(200)));
    assert!(!node.is_ready().await);
}

#[tokio::test]
async fn a_node_that_said_it_is_ready_is_not_ready_while_its_ops_port_does_not_answer() {
    let node = running_node(NOTHING_LISTENS);
    node.logs
        .push(r#"{"level":"INFO","msg":"this node is ready"}"#.to_owned());

    assert_eq!(node.ready_status().await, Ok(None));
    assert!(!node.is_ready().await);
}

#[tokio::test]
async fn a_node_is_ready_once_it_said_so_and_its_ops_port_answers_readyz_with_200() {
    let node = running_node(foreign_ready_server().await);
    node.logs
        .push(r#"{"level":"INFO","msg":"this node is ready"}"#.to_owned());

    assert!(node.is_ready().await);
}

#[tokio::test]
async fn a_node_that_logged_other_lines_has_not_said_it_is_ready() {
    let node = running_node(foreign_ready_server().await);
    node.logs
        .push(r#"{"level":"INFO","msg":"this node is draining"}"#.to_owned());

    assert!(!node.is_ready().await);
}

/// Accepts every connection on a port of its own and never answers one, and says which port that is. The
/// accepted streams are kept open until the test ends.
async fn silent_server() -> u16 {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("a port is free");
    let port = listener.local_addr().expect("an address").port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _peer)) = listener.accept().await {
            held.push(stream);
        }
    });
    port
}

#[tokio::test(start_paused = true)]
async fn a_status_read_that_is_never_answered_is_a_stall_naming_the_path_and_the_bound_it_was_given()
 {
    let node = running_node(silent_server().await);
    let bound = Duration::from_millis(100);

    let stalled = node.status_within("/readyz", bound).await;

    assert_eq!(
        stalled,
        Err(Stalled {
            what: "the answer of /readyz",
            within: bound
        })
    );
}

#[tokio::test]
async fn a_status_read_that_is_answered_within_its_bound_reads_the_status() {
    let node = running_node(foreign_ready_server().await);

    assert_eq!(node.status_within("/livez", GRACE).await, Ok(Some(200)));
}

#[tokio::test]
async fn every_http_read_of_a_node_is_given_the_failure_bound_of_the_suite() {
    assert_eq!(HTTP_READ_BOUND, GRACE);
}

#[tokio::test]
async fn the_warnings_and_errors_a_node_prints_are_noted_as_alarms_and_the_rest_is_not() {
    let alarms = Arc::new(Alarms::new());
    let logs = Logs::noting_in(Arc::clone(&alarms));
    let printed: &'static [u8] = br#"{"level":"INFO","msg":"this node is ready"}
{"level":"WARN","msg":"a due entry was not handled; it comes due again"}
"#;

    logs.collect_from(printed);
    logs.completed(GRACE).await.expect("the stream ends");

    assert_eq!(
        alarms.lines(),
        vec![
            r#"{"level":"WARN","msg":"a due entry was not handled; it comes due again"}"#
                .to_owned()
        ]
    );
    assert_eq!(logs.lines().len(), 2);
}

fn logs_of(lines: &[&str]) -> Logs {
    let logs = Logs::default();
    for line in lines {
        logs.push((*line).to_owned());
    }
    logs
}

#[test]
fn logs_say_a_message_of_a_field_when_a_line_of_that_message_carries_that_value() {
    let logs = logs_of(&[
        "not json at all",
        r#"{"level":"DEBUG","msg":"a call watch is open","call_id":"c-1"}"#,
    ]);

    assert!(logs.says("a call watch is open", "call_id", "c-1"));
}

#[test]
fn logs_do_not_say_a_message_for_another_value_another_field_or_another_message() {
    let logs = logs_of(&[
        r#"{"level":"DEBUG","msg":"a call watch is open","call_id":"c-1"}"#,
        r#"{"level":"DEBUG","msg":"a call watch closed","call_id":"c-2"}"#,
    ]);

    assert_eq!(
        (
            logs.says("a call watch is open", "call_id", "c-2"),
            logs.says("a call watch is open", "group", "c-1"),
            logs.says("a call watch is closed", "call_id", "c-1"),
        ),
        (false, false, false)
    );
}

#[test]
fn logs_count_the_lines_of_a_message_of_a_field_that_carry_a_value() {
    let logs = logs_of(&[
        r#"{"level":"DEBUG","msg":"a claim ended","reg_id":"r-1"}"#,
        r#"{"level":"DEBUG","msg":"a claim ended","reg_id":"r-2"}"#,
        "not json at all",
        r#"{"level":"DEBUG","msg":"a claim ended","reg_id":"r-1"}"#,
        r#"{"level":"DEBUG","msg":"a claim began","reg_id":"r-1"}"#,
    ]);

    assert_eq!(
        (
            logs.times_said("a claim ended", "reg_id", "r-1"),
            logs.times_said("a claim ended", "reg_id", "r-2"),
            logs.times_said("a claim ended", "reg_id", "r-3"),
            logs.times_said("a claim ended", "group", "r-1"),
            logs.times_said("a claim began", "reg_id", "r-1"),
        ),
        (2, 1, 0, 0, 1)
    );
}

fn launch_with(interference: bool) -> Launch {
    Launch {
        binary: PathBuf::from("ostrel"),
        dir: PathBuf::from("/the/dir/of/the/cluster"),
        cluster_name: "e2e-test".to_owned(),
        backend_url: "redis://127.0.0.1:1".to_owned(),
        control_issuer: "http://127.0.0.1:1".to_owned(),
        control_jwks_uri: "http://127.0.0.1:1/jwks".to_owned(),
        timing: Timing::default(),
        extra: Extra {
            interference,
            ..Extra::default()
        },
    }
}

#[test]
fn a_node_honours_the_arm_files_of_its_cluster_only_where_the_scenario_asks() {
    assert_eq!(
        chaos_dir_of(&launch_with(true)),
        Some(Path::new("/the/dir/of/the/cluster"))
    );
}

#[test]
fn a_node_of_a_scenario_that_arms_nothing_is_told_of_no_directory() {
    assert_eq!(chaos_dir_of(&launch_with(false)), None);
}

#[test]
fn a_node_is_told_the_file_of_its_profile_only_where_the_launch_names_one() {
    let mut launch = launch_with(false);
    assert_eq!(profile_output_of(&launch), None);

    launch.extra.profile_output = Some(PathBuf::from("/profiles/node.folded"));

    assert_eq!(
        profile_output_of(&launch),
        Some(Path::new("/profiles/node.folded"))
    );
}

#[test]
fn a_node_of_a_scenario_with_no_key_service_is_given_no_aws_environment() {
    assert_eq!(kms_environment_of(&launch_with(false), "launch-1"), vec![]);
}

#[test]
fn a_node_is_given_the_fake_key_service_and_credentials_named_by_its_launch() {
    let mut launch = launch_with(false);
    launch.extra.kms_endpoint = Some("http://127.0.0.1:4566".to_owned());

    let environment: std::collections::BTreeMap<_, _> = kms_environment_of(&launch, "launch-1")
        .into_iter()
        .collect();

    assert_eq!(
        environment,
        [
            ("AWS_ACCESS_KEY_ID", "launch-1"),
            ("AWS_EC2_METADATA_DISABLED", "true"),
            ("AWS_ENDPOINT_URL_KMS", "http://127.0.0.1:4566"),
            ("AWS_REGION", "eu-west-1"),
            ("AWS_SECRET_ACCESS_KEY", "test-secret"),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
    );
}

#[test]
fn two_launches_of_one_key_service_are_two_callers_of_it() {
    let mut launch = launch_with(false);
    launch.extra.kms_endpoint = Some("http://127.0.0.1:4566".to_owned());

    assert_ne!(
        kms_environment_of(&launch, "launch-1"),
        kms_environment_of(&launch, "launch-2")
    );
}

fn relay_at(port: u16) -> std::net::SocketAddr {
    std::net::SocketAddr::from(([127, 0, 0, 1], port))
}

#[test]
fn the_relay_of_a_redis_url_replaces_its_host_and_port() {
    assert_eq!(
        relayed_url("redis://127.0.0.1:6379", relay_at(4000)).unwrap(),
        "redis://127.0.0.1:4000"
    );
    assert_eq!(
        backend_authority("redis://127.0.0.1:6379").unwrap(),
        "127.0.0.1:6379"
    );
}

#[test]
fn the_relay_of_a_postgres_url_keeps_its_credentials_its_database_and_its_options() {
    let url = "postgres://postgres:ostrel-e2e@127.0.0.1:55001/postgres?sslmode=disable";

    assert_eq!(
        relayed_url(url, relay_at(4000)).unwrap(),
        "postgres://postgres:ostrel-e2e@127.0.0.1:4000/postgres?sslmode=disable"
    );
    assert_eq!(backend_authority(url).unwrap(), "127.0.0.1:55001");
}

#[test]
fn the_relay_of_a_postgres_url_with_no_credentials_and_no_path_has_neither() {
    assert_eq!(
        relayed_url("postgres://db.local:5432", relay_at(4000)).unwrap(),
        "postgres://127.0.0.1:4000"
    );
}

#[test]
fn a_url_that_is_neither_redis_nor_postgres_has_no_relay() {
    let refused = relayed_url("http://127.0.0.1:80", relay_at(4000)).unwrap_err();

    assert_eq!(
        refused.to_string(),
        "`http://127.0.0.1:80` is not a redis:// or postgres:// URL"
    );
}
