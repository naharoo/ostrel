use tokio::io::AsyncWriteExt as _;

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
