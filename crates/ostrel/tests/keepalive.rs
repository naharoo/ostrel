//! The keepalive of a data listener is driven by the clock the node was given: a client that answers nothing
//! is sent a PING when that clock reaches the interval, and is cut when it reaches the timeout after the PING.
//!
//! The node runs on a clock that stands still until the test moves it. Each step waits for the node to ask the
//! clock for the wait it is about to be moved past, so no step depends on how long anything takes.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel::dev::settings::DevSettings;
use ostrel::node::embedding::{Embedding, dev_embedded};
use ostrel_backend::{Clock, ManualClock, Sleep, instant_after};
use ostrel_config::ConfigDuration;
use ostrel_gateway_proto::identifiers::Ts;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::{Notify, oneshot};

type Outcome = Result<(), String>;

/// Only reports a failure: nothing of the node is waited on for this long unless it never happened.
const FAILURE_BOUND: Duration = Duration::from_secs(60);

const INTERVAL: Duration = Duration::from_secs(7);
const TIMEOUT: Duration = Duration::from_secs(3);

const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const FRAME_HEADERS: u8 = 0x1;
const FRAME_SETTINGS: u8 = 0x4;
const FRAME_PING: u8 = 0x6;
const FLAG_END_STREAM: u8 = 0x1;
const FLAG_ACK: u8 = 0x1;
const FLAG_END_HEADERS: u8 = 0x4;

/// A manual clock that says which instants the node has asked to wait for.
struct Watched {
    inner: ManualClock,
    asked: Mutex<Vec<Ts>>,
    changed: Notify,
}

impl Clock for Watched {
    fn now(&self) -> Ts {
        self.inner.now()
    }

    fn sleep_until(&self, until: Ts) -> Sleep<'_> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(until);
        self.changed.notify_waiters();
        self.inner.sleep_until(until)
    }
}

impl Watched {
    fn at_the_epoch() -> Arc<Self> {
        Arc::new(Self {
            inner: ManualClock::new(Ts::UNIX_EPOCH),
            asked: Mutex::new(Vec::new()),
            changed: Notify::new(),
        })
    }

    fn has_been_asked_to_wait_for(&self, until: Ts) -> bool {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&until)
    }

    /// Resolves once the node has asked the clock to wait until `after` from the instant the clock reads now.
    async fn waited_for(&self, after: Duration) -> Outcome {
        let until =
            instant_after(self.now(), after).ok_or("the wait ends past the largest time")?;
        let asking = async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if self.has_been_asked_to_wait_for(until) {
                    return;
                }
                changed.await;
            }
        };
        tokio::time::timeout(FAILURE_BOUND, asking)
            .await
            .map_err(|_elapsed| format!("the node never waited on the clock for {after:?}"))
    }

    fn advance(&self, by: Duration) -> Outcome {
        self.inner
            .advance(by)
            .map(|_now| ())
            .map_err(|error| error.to_string())
    }
}

fn h2_frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let length = u32::try_from(payload.len())
        .map_err(|error| error.to_string())?
        .to_be_bytes();
    let mut bytes = vec![length[1], length[2], length[3], kind, flags];
    bytes.extend_from_slice(&stream.to_be_bytes());
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

struct Frame {
    kind: u8,
    flags: u8,
    stream: u32,
}

async fn next_frame(client: &mut TcpStream) -> Result<Frame, std::io::Error> {
    let mut header = [0_u8; 9];
    client.read_exact(&mut header).await?;
    let length = u32::from_be_bytes([0, header[0], header[1], header[2]]);
    let mut payload = vec![0_u8; usize::try_from(length).unwrap_or(usize::MAX)];
    client.read_exact(&mut payload).await?;
    Ok(Frame {
        kind: header[3],
        flags: header[4],
        stream: u32::from_be_bytes([header[5], header[6], header[7], header[8]]),
    })
}

/// Reads frames until one satisfies `found`, and fails when the node ends the connection first.
async fn until_frame(
    client: &mut TcpStream,
    what: &str,
    found: impl Fn(&Frame) -> bool,
) -> Outcome {
    let reading = async {
        loop {
            let frame = next_frame(client)
                .await
                .map_err(|error| format!("the node ended the connection before {what}: {error}"))?;
            if found(&frame) {
                return Ok(());
            }
        }
    };
    tokio::time::timeout(FAILURE_BOUND, reading)
        .await
        .map_err(|_elapsed| format!("the node never sent {what}"))?
}

/// Reads until the node ends the connection, which it does only for this client's own silence.
async fn until_ended_by_the_node(client: &mut TcpStream) -> Outcome {
    let reading = async { while next_frame(client).await.is_ok() {} };
    tokio::time::timeout(FAILURE_BOUND, reading)
        .await
        .map_err(|_elapsed| {
            "the node never ended the connection of a client that answered no PING".to_owned()
        })
}

/// A client that completed the HTTP/2 handshake and had one request answered, which it then leaves silent.
async fn client_that_then_answers_nothing(address: SocketAddr) -> Result<TcpStream, String> {
    let io = |error: std::io::Error| error.to_string();
    let mut client = TcpStream::connect(address).await.map_err(io)?;
    client.write_all(H2_PREFACE).await.map_err(io)?;
    client
        .write_all(&h2_frame(FRAME_SETTINGS, 0, 0, &[])?)
        .await
        .map_err(io)?;
    let headers = [&[0x83_u8, 0x86, 0x84, 0x01, 0x04][..], b"node"].concat();
    client
        .write_all(&h2_frame(
            FRAME_HEADERS,
            FLAG_END_HEADERS | FLAG_END_STREAM,
            1,
            &headers,
        )?)
        .await
        .map_err(io)?;
    until_frame(&mut client, "the answer to its request", |frame| {
        frame.stream == 1
    })
    .await?;
    Ok(client)
}

async fn scenario(clock: &Watched, address: SocketAddr) -> Outcome {
    let mut client = client_that_then_answers_nothing(address).await?;
    clock.waited_for(INTERVAL).await?;

    clock.advance(INTERVAL)?;
    until_frame(&mut client, "its keepalive PING", |frame| {
        frame.kind == FRAME_PING && frame.flags & FLAG_ACK == 0
    })
    .await?;
    clock.waited_for(TIMEOUT).await?;

    clock.advance(TIMEOUT)?;
    until_ended_by_the_node(&mut client).await
}

#[tokio::test]
async fn a_listener_pings_a_silent_client_when_its_clock_reaches_the_interval_and_cuts_it_when_the_clock_reaches_the_timeout()
-> Outcome {
    let mut settings = DevSettings::built_in().on_free_ports();
    let listener = settings
        .config
        .listeners
        .first_mut()
        .ok_or("the built-in config has no listener")?;
    listener.keepalive.interval = ConfigDuration::from_secs(INTERVAL.as_secs());
    listener.keepalive.timeout = ConfigDuration::from_secs(TIMEOUT.as_secs());
    let clock = Watched::at_the_epoch();
    let (embedding, bound) = Embedding::on(Arc::clone(&clock) as Arc<dyn Clock>);
    let (stop, stopped) = oneshot::channel::<()>();

    let node = dev_embedded(&settings, embedding, async {
        drop(stopped.await);
    });
    let driving = async {
        let ports = bound
            .await
            .map_err(|_never_ready| "the node never reported its ports".to_owned())?;
        let address = ports.listener("dev").ok_or("no data listener")?;
        let outcome = scenario(&clock, address).await;
        let _asked = stop.send(());
        outcome
    };
    let (ended, outcome) = tokio::join!(node, driving);

    ended.map_err(|abort| abort.to_string())?;
    outcome
}
