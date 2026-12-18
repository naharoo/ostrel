use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// The most a test waits for another thread, which only decides how long a failure takes to be reported.
const FAILURE_BOUND: Duration = Duration::from_secs(30);

const LAUNCH: &str = "launch-a";

fn bound() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").expect("a listener on a port of its own")
}

fn tallied(name: &str, count: u64) -> Answer {
    Answer {
        tallies: std::collections::BTreeMap::from([(name.to_owned(), count)]),
        ..Answer::default()
    }
}

fn nothing_to_advance() -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(|| {})
}

#[test]
fn each_ask_is_answered_from_a_state_read_after_that_ask() {
    let reads = Arc::new(AtomicU64::new(0));
    let listener = bound();
    let source = {
        let reads = Arc::clone(&reads);
        Arc::new(move || tallied("reads", reads.fetch_add(1, Ordering::SeqCst) + 1))
    };
    let probe = serve(&listener, LAUNCH, source, nothing_to_advance()).expect("the probe serves");

    let first = ask(probe.port(), LAUNCH).expect("the first ask is answered");
    let second = ask(probe.port(), LAUNCH).expect("the second ask is answered");

    assert_eq!(first, tallied("reads", 1));
    assert_eq!(second, tallied("reads", 2));
}

#[test]
fn a_nudge_runs_the_advance_once_for_each_message() {
    let listener = bound();
    let (ran, running) = mpsc::channel();
    let advance: Arc<dyn Fn() + Send + Sync> = {
        let ran = std::sync::Mutex::new(ran);
        Arc::new(move || {
            ran.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .send(())
                .expect("the test listens");
        })
    };
    let probe =
        serve(&listener, LAUNCH, Arc::new(Answer::default), advance).expect("the probe serves");

    nudge(probe.port()).expect("the first nudge is sent");
    nudge(probe.port()).expect("the second nudge is sent");

    for _ in 0..2 {
        running
            .recv_timeout(FAILURE_BOUND)
            .expect("the advance ran for the message");
    }
    assert_eq!(
        running.try_recv(),
        Err(mpsc::TryRecvError::Empty),
        "two messages ran it twice"
    );
}

#[test]
fn an_ask_is_answered_while_an_advance_is_still_running() {
    let listener = bound();
    let (entered, has_entered) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let advance: Arc<dyn Fn() + Send + Sync> = {
        let entered = std::sync::Mutex::new(entered);
        let released = std::sync::Mutex::new(released);
        Arc::new(move || {
            entered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .send(())
                .expect("the test listens");
            released
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .recv_timeout(FAILURE_BOUND)
                .expect("the test releases the advance");
        })
    };
    let probe = serve(&listener, LAUNCH, Arc::new(|| tallied("steps", 9)), advance)
        .expect("the probe serves");
    nudge(probe.port()).expect("the nudge is sent");
    has_entered
        .recv_timeout(FAILURE_BOUND)
        .expect("the advance is running");

    let answer = ask(probe.port(), LAUNCH).expect("an ask is answered while the advance holds");

    assert_eq!(answer, tallied("steps", 9));
    release.send(()).expect("the advance is waiting");
}

#[test]
fn a_line_the_probe_does_not_know_is_refused_with_the_line() {
    let listener = bound();
    let probe = serve(
        &listener,
        LAUNCH,
        Arc::new(Answer::default),
        nothing_to_advance(),
    )
    .expect("the probe serves");
    let mut stream = TcpStream::connect(("127.0.0.1", probe.port())).expect("the probe listens");
    stream
        .write_all(b"frobnicate\n")
        .expect("the line is written");

    let mut answer = String::new();
    stream
        .read_to_string(&mut answer)
        .expect("the answer is read to its end");

    assert_eq!(answer, "refused frobnicate\n");
}

#[test]
fn an_ask_whose_connection_is_closed_without_an_answer_is_unreadable() {
    let listener = bound();
    let port = listener
        .local_addr()
        .expect("the listener has an address")
        .port();
    let closing = std::thread::spawn(move || {
        let (stream, _peer) = listener.accept().expect("the ask connects");
        let mut line = String::new();
        BufReader::new(&stream)
            .read_line(&mut line)
            .expect("the ask is read");
        drop(stream);
    });

    let asked = ask(port, LAUNCH);
    closing.join().expect("the closing thread ended");

    assert_eq!(
        asked,
        Err(ProbeError::Unreadable(Unreadable {
            line: String::new()
        }))
    );
}

#[test]
fn an_ask_of_a_probe_that_refuses_it_says_so() {
    let listener = bound();
    let port = listener
        .local_addr()
        .expect("the listener has an address")
        .port();
    let refusing = std::thread::spawn(move || {
        let (mut stream, _peer) = listener.accept().expect("the ask connects");
        let mut line = String::new();
        BufReader::new(&stream)
            .read_line(&mut line)
            .expect("the ask is read");
        stream
            .write_all(b"refused loops\n")
            .expect("the refusal is written");
    });

    let asked = ask(port, LAUNCH);
    refusing.join().expect("the refusing thread ended");

    assert_eq!(asked, Err(ProbeError::Refused("loops".to_owned())));
}

#[test]
fn an_ask_that_names_another_launch_is_refused_with_the_line() {
    let listener = bound();
    let probe = serve(
        &listener,
        LAUNCH,
        Arc::new(|| tallied("steps", 9)),
        nothing_to_advance(),
    )
    .expect("the probe serves");

    let asked = ask(probe.port(), "launch-b");

    assert_eq!(asked, Err(ProbeError::Refused("loops launch-b".to_owned())));
}

/// A listener that accepts nothing and whose queue is full, so a connect to it cannot complete. The listener
/// and the connections that fill it are kept for the whole test. Each filling connect is given the failure
/// bound of the harness: one into a queue with room completes, and only the one that finds it full fails, by
/// timing out; any other failure is a host this test cannot be run on, and says so.
fn full_listener() -> (tokio::net::TcpListener, u16, Vec<TcpStream>) {
    let socket = tokio::net::TcpSocket::new_v4().expect("a socket");
    socket
        .bind("127.0.0.1:0".parse().expect("an address"))
        .expect("a port");
    let port = socket.local_addr().expect("an address").port();
    let listener = socket.listen(1).expect("a listener");
    let mut queued = Vec::new();
    for _ in 0..64 {
        match TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), crate::wait::GRACE) {
            Ok(connection) => queued.push(connection),
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                return (listener, port, queued);
            }
            Err(error) => panic!("a connect to a listener of a queue of one failed: {error}"),
        }
    }
    panic!("a listener with a queue of one took 64 connections without filling");
}

#[tokio::test]
async fn a_nudge_of_a_probe_that_takes_no_more_connections_fails_instead_of_waiting_for_one() {
    let (_listener, port, _queued) = full_listener();
    let (done, answered) = mpsc::channel();
    std::thread::spawn(move || {
        let _sent = done.send(nudge_within(port, Duration::from_millis(200)));
    });

    let nudged = answered
        .recv_timeout(Duration::from_secs(20))
        .expect("the nudge ended: it gave up on the connection");

    let Err(ProbeError::Io(reason)) = nudged else {
        panic!("the nudge did not fail on I/O: {nudged:?}");
    };
    assert!(
        reason.contains("timed out"),
        "the nudge failed, but not by timing out: {reason}"
    );
}

#[test]
fn a_release_runs_the_release_once_for_each_message_and_is_answered_after_it_ran() {
    let listener = bound();
    let released = Arc::new(AtomicU64::new(0));
    let release: Arc<dyn Fn() + Send + Sync> = {
        let released = Arc::clone(&released);
        Arc::new(move || {
            released.fetch_add(1, Ordering::SeqCst);
        })
    };
    let probe = serve_releasing(
        &listener,
        LAUNCH,
        Arc::new(Answer::default),
        nothing_to_advance(),
        release,
    )
    .expect("the probe serves");

    tell_pauses_ended(probe.port()).expect("the first release is answered");
    assert_eq!(released.load(Ordering::SeqCst), 1);
    tell_pauses_ended(probe.port()).expect("the second release is answered");

    assert_eq!(released.load(Ordering::SeqCst), 2);
}

/// A listener that takes one connection, reads its line, writes `reply` and closes: a probe that says something
/// other than `done`, or nothing.
fn answering_once_with(reply: &'static str) -> u16 {
    let listener = bound();
    let port = listener.local_addr().expect("the address").port();
    std::thread::spawn(move || {
        let (stream, _peer) = listener.accept().expect("a connection");
        let mut line = String::new();
        BufReader::new(&stream)
            .read_line(&mut line)
            .expect("the line");
        (&stream)
            .write_all(reply.as_bytes())
            .expect("the reply is written");
    });
    port
}

#[test]
fn a_release_is_told_only_when_the_probe_says_done() {
    assert_eq!(
        tell_pauses_ended(answering_once_with("")),
        Err(ProbeError::NotDone(String::new())),
        "a probe that closes without an answer did not release"
    );
    assert_eq!(
        tell_pauses_ended(answering_once_with("later\n")),
        Err(ProbeError::NotDone("later\n".to_owned()))
    );
    assert_eq!(tell_pauses_ended(answering_once_with("done\n")), Ok(()));
}
