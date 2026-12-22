use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::{HttpReadiness, ShellReset};
use crate::reset::{NotReady, Readiness as _, ResetRunner as _};

/// A node's ops port that answers each request with the next of `statuses`, and the last one thereafter, counting
/// the requests it answered. The count is read after the answer was, so it is exact.
async fn ops_port(
    statuses: &'static [u16],
) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port binds");
    let url = format!("http://{}", listener.local_addr().expect("a bound address"));
    let seen = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&seen);
    let serving = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _peer)) = listener.accept().await else {
                return;
            };
            let mut request = vec![0_u8; 4096];
            if stream.read(&mut request).await.is_err() {
                continue;
            }
            let answered = counted.fetch_add(1, Ordering::SeqCst);
            let status = statuses
                .get(answered)
                .or_else(|| statuses.last())
                .copied()
                .unwrap_or(500);
            let response =
                format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            drop(stream.write_all(response.as_bytes()).await);
        }
    });
    (url, seen, serving)
}

const NO_PACE: Duration = Duration::ZERO;

#[tokio::test]
async fn a_command_that_succeeds_answers_its_exit_code_zero() {
    assert_eq!(ShellReset::new("exit 0").run().await, Ok(Some(0)));
}

#[tokio::test]
async fn a_command_that_fails_answers_its_own_exit_code() {
    assert_eq!(ShellReset::new("exit 3").run().await, Ok(Some(3)));
}

#[tokio::test]
async fn a_command_a_signal_ends_answers_no_code() {
    assert_eq!(ShellReset::new("kill -9 $$").run().await, Ok(None));
}

#[tokio::test]
async fn a_command_is_read_by_a_shell_so_that_its_own_pipeline_runs() {
    assert_eq!(
        ShellReset::new("test \"$(echo a b | wc -w | tr -d ' ')\" = 2 && exit 7")
            .run()
            .await,
        Ok(Some(7))
    );
}

#[tokio::test]
async fn a_node_that_answers_ready_at_once_is_asked_once() {
    let (url, seen, serving) = ops_port(&[200]).await;
    let readiness = HttpReadiness::new(5, NO_PACE);
    assert_eq!(readiness.until_ready(&url).await, Ok(()));
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    serving.abort();
}

#[tokio::test]
async fn a_node_that_is_unready_twice_and_then_ready_is_asked_three_times() {
    let (url, seen, serving) = ops_port(&[503, 503, 200]).await;
    let readiness = HttpReadiness::new(5, NO_PACE);
    assert_eq!(readiness.until_ready(&url).await, Ok(()));
    assert_eq!(seen.load(Ordering::SeqCst), 3);
    serving.abort();
}

#[tokio::test]
async fn a_node_that_is_never_ready_is_asked_exactly_the_polls_allowed_and_fails() {
    let (url, seen, serving) = ops_port(&[503]).await;
    let readiness = HttpReadiness::new(3, NO_PACE);
    assert_eq!(readiness.until_ready(&url).await, Err(NotReady));
    assert_eq!(seen.load(Ordering::SeqCst), 3);
    serving.abort();
}
