use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::net::TcpListener;

use std::time::Duration;

use crate::published_port::{Bounds, Speaks, Unanswering, until_answers};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

const FAR: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(50);

/// What the fake does with the connections it accepts, in the order they come; after the list, it answers.
#[derive(Clone, Copy)]
enum Accepted {
    /// Accepts and holds the connection open without a word, as a forwarder whose service is not there yet.
    Silent,
    /// Accepts and closes the connection before it is asked anything.
    Closed,
    /// Reads the command, then closes the connection without answering, which the client always sees as the end of
    /// the stream and never as a reset.
    ReadsThenCloses,
    /// Answers with something that is not a `PONG`.
    Refusing,
    /// Answers a plaintext command as a TLS server does: with an alert record.
    Alerting,
}

struct Fake {
    address: String,
    answered: Arc<AtomicUsize>,
}

async fn fake(before_answering: &'static [Accepted], then_answers: bool) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("its address").to_string();
    let answered = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&answered);
    tokio::spawn(async move {
        let mut accepted = 0_usize;
        let mut held = Vec::new();
        loop {
            let Ok((mut stream, _peer)) = listener.accept().await else {
                return;
            };
            let behaviour = before_answering.get(accepted).copied();
            accepted += 1;
            match behaviour {
                Some(Accepted::Closed) => drop(stream),
                Some(Accepted::ReadsThenCloses) => {
                    let mut command = [0_u8; 6];
                    drop(stream.read_exact(&mut command).await);
                }
                Some(Accepted::Alerting) => {
                    let mut command = [0_u8; 6];
                    if stream.read_exact(&mut command).await.is_ok() {
                        counted.fetch_add(1, Ordering::SeqCst);
                        drop(stream.write_all(&[0x15, 3, 3, 0, 2, 2, 0x16]).await);
                    }
                    held.push(stream);
                }
                Some(Accepted::Refusing) => {
                    let mut command = [0_u8; 6];
                    if stream.read_exact(&mut command).await.is_ok() {
                        drop(stream.write_all(b"-LOADING\r\n").await);
                    }
                    held.push(stream);
                }
                None if then_answers => {
                    let mut command = [0_u8; 6];
                    if stream.read_exact(&mut command).await.is_ok() {
                        counted.fetch_add(1, Ordering::SeqCst);
                        drop(stream.write_all(b"+PONG\r\n").await);
                    }
                    held.push(stream);
                }
                Some(Accepted::Silent) | None => held.push(stream),
            }
        }
    });
    Fake { address, answered }
}

fn patient() -> Bounds {
    Bounds {
        within: FAR,
        attempt: SHORT,
    }
}

#[tokio::test(start_paused = true)]
async fn a_port_that_accepts_and_does_not_answer_is_not_open_until_it_answers() {
    let server = fake(&[Accepted::Silent, Accepted::Silent], true).await;

    until_answers("redis", &server.address, Speaks::Plain, patient())
        .await
        .expect("the third connection is answered");

    assert_eq!(server.answered.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_port_that_accepts_and_closes_is_not_open_until_it_answers() {
    let server = fake(&[Accepted::Closed, Accepted::Closed], true).await;

    until_answers("redis", &server.address, Speaks::Plain, patient())
        .await
        .expect("the third connection is answered");

    assert_eq!(server.answered.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_answers_something_else_is_asked_again() {
    let server = fake(&[Accepted::Refusing], true).await;

    until_answers("redis", &server.address, Speaks::Plain, patient())
        .await
        .expect("the second connection is answered");

    assert_eq!(server.answered.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_port_that_never_answers_fails_naming_the_container_the_address_and_the_last_attempt() {
    let server = fake(&[], false).await;
    let bounds = Bounds {
        within: Duration::from_millis(300),
        attempt: SHORT,
    };

    let failure = until_answers("redis-7", &server.address, Speaks::Plain, bounds)
        .await
        .expect_err("nothing answers");

    assert_eq!(
        failure,
        Unanswering {
            container: "redis-7".to_owned(),
            address: server.address.clone(),
            within: Duration::from_millis(300),
            last: "no answer within 50ms".to_owned(),
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_port_that_closes_every_connection_reports_the_close() {
    let server = fake(&[Accepted::ReadsThenCloses; 1000], false).await;
    let bounds = Bounds {
        within: Duration::from_millis(300),
        attempt: FAR,
    };

    let failure = until_answers("redis", &server.address, Speaks::Plain, bounds)
        .await
        .expect_err("nothing answers");

    assert_eq!(failure.last, "closed before answering: early eof");
}

#[tokio::test(start_paused = true)]
async fn a_tls_port_is_open_when_the_service_answers_a_malformed_handshake_with_an_alert() {
    let server = fake(
        &[Accepted::Closed, Accepted::Silent, Accepted::Alerting],
        false,
    )
    .await;

    until_answers("redis", &server.address, Speaks::Tls, patient())
        .await
        .expect("the third connection is answered");

    assert_eq!(server.answered.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_tls_port_is_not_open_when_it_answers_a_malformed_handshake_with_text() {
    let server = fake(&[Accepted::Refusing; 1000], false).await;
    let bounds = Bounds {
        within: Duration::from_millis(300),
        attempt: FAR,
    };

    let failure = until_answers("redis", &server.address, Speaks::Tls, bounds)
        .await
        .expect_err("a TLS server never answers with text");

    assert_eq!(failure.last, "answered \"-\"");
}
