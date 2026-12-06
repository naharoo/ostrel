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

/// Answers every request on `port` with 200, as another node's ops port does once it is ready.
async fn foreign_ready_server(port: u16) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("the port is free");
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
}

fn running_node() -> Node {
    node_around(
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
    let node = running_node();
    foreign_ready_server(node.ports.ops).await;

    assert_eq!(node.ready_status().await, Some(200));
    assert!(!node.is_ready().await);
}

#[tokio::test]
async fn a_node_that_said_it_is_ready_is_not_ready_while_its_ops_port_does_not_answer() {
    let node = running_node();
    node.logs
        .push(r#"{"level":"INFO","msg":"this node is ready"}"#.to_owned());

    assert_eq!(node.ready_status().await, None);
    assert!(!node.is_ready().await);
}

#[tokio::test]
async fn a_node_is_ready_once_it_said_so_and_its_ops_port_answers_readyz_with_200() {
    let node = running_node();
    foreign_ready_server(node.ports.ops).await;
    node.logs
        .push(r#"{"level":"INFO","msg":"this node is ready"}"#.to_owned());

    assert!(node.is_ready().await);
}

#[tokio::test]
async fn a_node_that_logged_other_lines_has_not_said_it_is_ready() {
    let node = running_node();
    foreign_ready_server(node.ports.ops).await;
    node.logs
        .push(r#"{"level":"INFO","msg":"this node is draining"}"#.to_owned());

    assert!(!node.is_ready().await);
}
