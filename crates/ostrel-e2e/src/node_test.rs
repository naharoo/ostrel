use std::path::PathBuf;
use std::sync::Mutex;

use tokio::io::AsyncWriteExt as _;
use tokio::process::{Child, Command};

use super::*;
use crate::wait::until;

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
    let lines = until("both lines collected", Duration::from_secs(5), || async {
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
    let mut lines = until("both lines collected", Duration::from_secs(5), || async {
        let lines = logs.lines();
        (lines.len() == 2).then_some(lines)
    })
    .await
    .expect("both streams are read");

    lines.sort();
    assert_eq!(lines, ["from err", "from out"]);
}

fn node_around(child: Child) -> Node {
    Node {
        child: Mutex::new(child),
        ports: Ports::allocate().expect("ports are free"),
        logs: Logs::default(),
        config_path: PathBuf::new(),
        http: reqwest::Client::new(),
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
    let node = node_around(child);

    assert_eq!(node.pid(), expected);
    assert!(expected.is_some());
}

#[tokio::test]
async fn a_node_that_exited_has_no_pid_although_nobody_waited_for_its_exit() {
    let child = Command::new("true")
        .kill_on_drop(true)
        .spawn()
        .expect("true starts");
    let node = node_around(child);

    let gone = until("the node having no pid", Duration::from_secs(5), || async {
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
        redis_url: "redis://127.0.0.1:1".to_owned(),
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
