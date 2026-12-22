use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::{HttpReadiness, NotReady, ShellReset};
use crate::reset::ResetRunner as _;

/// A node's ops port that answers each request with the next of `statuses`, and the last one thereafter, counting
/// the requests it answered. The count is read after the answer was, so it is exact.
fn reset_of(command: &str) -> ShellReset {
    ShellReset::new(command, Duration::from_secs(60))
}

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
/// A failure bound of one ask, generous for a local answer.
const ASK_BOUND: Duration = Duration::from_secs(30);
/// What a stalled ask or a command is given before it is stopped: the bound is what the test exercises.
const SHORT_BOUND: Duration = Duration::from_millis(300);

#[tokio::test]
async fn a_command_that_succeeds_answers_its_exit_code_zero() {
    assert_eq!(reset_of("exit 0").run().await, Ok(Some(0)));
}

#[tokio::test]
async fn a_command_that_fails_answers_its_own_exit_code() {
    assert_eq!(reset_of("exit 3").run().await, Ok(Some(3)));
}

#[tokio::test]
async fn a_command_a_signal_ends_answers_no_code() {
    assert_eq!(reset_of("kill -9 $$").run().await, Ok(None));
}

#[tokio::test]
async fn a_command_is_read_by_a_shell_so_that_its_own_pipeline_runs() {
    assert_eq!(
        reset_of("test \"$(echo a b | wc -w | tr -d ' ')\" = 2 && exit 7")
            .run()
            .await,
        Ok(Some(7))
    );
}

#[tokio::test]
async fn a_node_that_answers_ready_at_once_is_asked_once() {
    let (url, seen, serving) = ops_port(&[200]).await;
    let readiness = HttpReadiness::new(5, NO_PACE, ASK_BOUND).expect("a client builds");
    assert_eq!(readiness.until_ready(&url).await, Ok(()));
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    serving.abort();
}

#[tokio::test]
async fn a_node_that_is_unready_twice_and_then_ready_is_asked_three_times() {
    let (url, seen, serving) = ops_port(&[503, 503, 200]).await;
    let readiness = HttpReadiness::new(5, NO_PACE, ASK_BOUND).expect("a client builds");
    assert_eq!(readiness.until_ready(&url).await, Ok(()));
    assert_eq!(seen.load(Ordering::SeqCst), 3);
    serving.abort();
}

#[tokio::test]
async fn a_node_that_is_never_ready_is_asked_exactly_the_polls_allowed_and_fails() {
    let (url, seen, serving) = ops_port(&[503]).await;
    let readiness = HttpReadiness::new(3, NO_PACE, ASK_BOUND).expect("a client builds");
    assert_eq!(readiness.until_ready(&url).await, Err(NotReady));
    assert_eq!(seen.load(Ordering::SeqCst), 3);
    serving.abort();
}

#[tokio::test]
async fn a_node_that_accepts_and_never_answers_is_given_up_on_after_each_ask_times_out() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port binds");
    let url = format!("http://{}", listener.local_addr().expect("a bound address"));
    let accepted = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&accepted);
    let holding = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _peer)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            held.push(stream);
        }
    });
    let readiness = HttpReadiness::new(2, NO_PACE, SHORT_BOUND).expect("a client builds");
    assert_eq!(readiness.until_ready(&url).await, Err(NotReady));
    assert_eq!(accepted.load(Ordering::SeqCst), 2);
    holding.abort();
}

#[tokio::test]
async fn a_command_that_does_not_end_within_its_bound_is_stopped_and_says_so() {
    let stopped = ShellReset::new("exec sleep 600", SHORT_BOUND).run().await;
    assert_eq!(
        stopped,
        Err("the reset command did not end within 300ms: it was stopped".to_owned())
    );
}

/// Whether the process is alive: one that exited and nobody reaped is a zombie and is not running.
fn is_running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rsplit_once(')')
                .and_then(|(_name, rest)| rest.trim_start().chars().next())
        })
        .is_some_and(|state| state != 'Z')
}

/// A script that starts a child, tells its pid and waits: a script of the shape of the bench environment's reset,
/// which runs the AWS CLI. Nothing is slept for: the test waits for the pid to be told.
#[tokio::test]
async fn a_reset_that_is_given_up_on_takes_the_children_of_its_script_with_it() {
    let told = std::env::temp_dir().join(format!("ostrel-bench-reset-{}.pid", std::process::id()));
    drop(std::fs::remove_file(&told));
    let script = format!("sleep 600 & echo $! > '{}'; wait", told.display());
    let running = tokio::spawn(async move { reset_of(&script).run().await });
    let child = loop {
        if let Some(pid) = std::fs::read_to_string(&told)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
        {
            break pid;
        }
        tokio::task::yield_now().await;
    };
    assert!(is_running(child), "the child of the script is not running");
    running.abort();
    drop(running.await);
    let mut checks = 0_u32;
    while is_running(child) {
        checks += 1;
        assert!(checks < 50_000, "the child of the script still runs");
        tokio::task::yield_now().await;
    }
    drop(std::fs::remove_file(&told));
}
