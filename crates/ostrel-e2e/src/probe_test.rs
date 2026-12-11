use std::io::{Read, Write};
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
    let probe = serve(&listener, LAUNCH, Arc::new(Answer::default), advance).expect("the probe serves");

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
    let probe =
        serve(
        &listener,
        LAUNCH,
        Arc::new(|| tallied("steps", 9)),
        advance,
    ).expect("the probe serves");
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
    let probe = serve(&listener, LAUNCH, Arc::new(Answer::default), nothing_to_advance())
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
        let (mut stream, _peer) = listener.accept().expect("the ask connects");
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(&stream), &mut line)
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
        std::io::BufRead::read_line(&mut std::io::BufReader::new(&stream), &mut line)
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

    assert_eq!(
        asked,
        Err(ProbeError::Refused("loops launch-b".to_owned()))
    );
}
