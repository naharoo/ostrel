use std::io;
use std::time::Duration;

use super::*;

const LONG: Duration = Duration::from_hours(24);

fn cannot_listen() -> io::Error {
    io::Error::other("no signal handler can be installed")
}

async fn arrives_after(wait: Duration) -> io::Result<()> {
    tokio::time::sleep(wait).await;
    Ok(())
}

fn fails_at_once() -> std::future::Ready<io::Result<()>> {
    std::future::ready(Err(cannot_listen()))
}

async fn answered(
    sigterm: impl Future<Output = io::Result<()>>,
    sigint: impl Future<Output = io::Result<()>>,
) -> Result<(), &'static str> {
    tokio::time::timeout(LONG, on_first_of(sigterm, sigint))
        .await
        .map_err(|_elapsed| "no signal ended the wait")
}

#[tokio::test(start_paused = true)]
async fn a_sigterm_ends_the_wait() {
    let ended = answered(
        arrives_after(Duration::from_secs(3)),
        std::future::pending(),
    )
    .await;

    assert_eq!(ended, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_sigint_ends_the_wait() {
    let ended = answered(
        std::future::pending(),
        arrives_after(Duration::from_secs(3)),
    )
    .await;

    assert_eq!(ended, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_sigint_that_cannot_be_listened_for_does_not_end_the_wait() {
    let ended = answered(std::future::pending(), fails_at_once()).await;

    assert_eq!(
        ended,
        Err("no signal ended the wait"),
        "a node whose SIGINT handler failed to install keeps serving"
    );
}

#[tokio::test(start_paused = true)]
async fn a_sigterm_still_ends_the_wait_when_sigint_cannot_be_listened_for() {
    let ended = answered(arrives_after(Duration::from_secs(3)), fails_at_once()).await;

    assert_eq!(ended, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_sigint_still_ends_the_wait_when_sigterm_cannot_be_listened_for() {
    let ended = answered(fails_at_once(), arrives_after(Duration::from_secs(3))).await;

    assert_eq!(ended, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_process_that_can_listen_for_no_signal_is_left_running() {
    let ended = answered(fails_at_once(), fails_at_once()).await;

    assert_eq!(ended, Err("no signal ended the wait"));
}
