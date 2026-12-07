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

fn arrives_in_three_seconds() -> Delivery {
    Box::pin(tokio::time::sleep(Duration::from_secs(3)))
}

fn never() -> Delivery {
    Box::pin(std::future::pending())
}

type Installed = std::cell::RefCell<Vec<SignalKind>>;

fn recording(installed: &Installed) -> impl Fn(SignalKind) -> io::Result<Delivery> {
    |kind| {
        installed.borrow_mut().push(kind);
        Ok(never())
    }
}

#[test]
fn both_handlers_are_installed_when_the_node_starts_listening_and_not_when_the_wait_is_first_polled()
 {
    let installed = Installed::default();

    let _listening = listen(&recording(&installed));

    assert_eq!(
        installed.into_inner(),
        vec![SignalKind::terminate(), SignalKind::interrupt()],
        "a signal sent before anything polls the wait must meet a handler"
    );
}

#[tokio::test(start_paused = true)]
async fn a_delivery_that_was_installed_ends_the_wait_when_it_arrives() {
    let listening = listen(&|kind| {
        if kind == SignalKind::terminate() {
            Ok(arrives_in_three_seconds())
        } else {
            Ok(never())
        }
    });

    let ended = tokio::time::timeout(LONG, listening).await;

    assert_eq!(ended, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_node_whose_handlers_cannot_be_installed_is_left_running() {
    let listening = listen(&|_kind| Err(cannot_listen()));

    let ended = tokio::time::timeout(LONG, listening).await;

    assert!(ended.is_err(), "no signal ended the wait");
}

#[tokio::test(start_paused = true)]
async fn a_sigterm_handler_that_failed_to_install_leaves_the_sigint_one_working() {
    let listening = listen(&|kind| {
        if kind == SignalKind::terminate() {
            Err(cannot_listen())
        } else {
            Ok(arrives_in_three_seconds())
        }
    });

    let ended = tokio::time::timeout(LONG, listening).await;

    assert_eq!(ended, Ok(()));
}
