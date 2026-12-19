//! A node that shuts down cuts the connections of a client that ignores the shutdown, on the runtime that
//! keeps running after the node returned: a process that exits, or a runtime that is dropped, closes every
//! socket whether or not the node cut anything, so only a node driven on the test's own runtime shows the cut.
//!
//! The runtime's time is paused, so `node.drain_timeout` and `node.shutdown_grace` are told apart by the time
//! the node took to return, which is exact. A real-time watchdog outside the paused clock fails a connection
//! that stays open.
//!
//! Why the instants hold on a machine of any speed: tokio advances the paused clock whenever the runtime is
//! idle, and only ever to the next timer. Before the shutdown is requested, every step is an observed
//! condition (the client's ping was answered, so the node has read its request on a connection it serves), and
//! no timer of the node can end a connection (the node sets no keepalive or idle timeout on its ports), so an
//! advance there changes nothing. After the request the client reads nothing until the node has returned, so
//! the shutdown ping is never acknowledged however early or late the clock advances, and the connection can
//! only be ended by the cut. From the timer of the bound onward the node needs no socket readiness: the cut
//! wakes its tasks through a watch and fails their reads and writes without I/O, so no advance to the later
//! bound can fire before the node has returned.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use ostrel::dev::settings::DevSettings;
use ostrel::node::embedding::{BoundPorts, Embedding, dev_embedded};
use ostrel_backend::ManualClock;
use ostrel_config::ConfigDuration;
use ostrel_gateway_proto::identifiers::Ts;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio::time::Instant;

type Ok = Result<(), String>;

/// How long the real clock lets a test run before it is failed: only a connection the node did not cut, which
/// nothing else ends, waits this long.
const WATCHDOG: Duration = Duration::from_secs(120);

const SHORT: u64 = 10;
const LONG: u64 = 100;

/// Runs `test` on a current-thread runtime with paused time, in a thread of its own so that the real clock can
/// fail it when it never ends.
fn on_paused_runtime<Test, Running>(what: &'static str, test: Test) -> Ok
where
    Test: FnOnce() -> Running + Send + 'static,
    Running: Future<Output = Ok>,
{
    let (done, outcome) = mpsc::channel();
    let _thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build();
        let result = match runtime {
            Ok(runtime) => runtime.block_on(test()),
            Err(error) => Err(error.to_string()),
        };
        drop(done.send(result));
    });
    outcome
        .recv_timeout(WATCHDOG)
        .map_err(|stalled| {
            format!("{what}: a connection the node should have cut stayed open ({stalled})")
        })?
        .map_err(|failed| format!("{what}: {failed}"))
}

const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const FRAME_HEADERS: u8 = 0x1;
const FRAME_SETTINGS: u8 = 0x4;
const FRAME_PING: u8 = 0x6;
const FLAG_ACK: u8 = 0x1;
const FLAG_END_HEADERS: u8 = 0x4;
const PING_TOKEN: [u8; 8] = *b"cutpingx";

fn h2_frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let length = u32::try_from(payload.len())
        .map_err(|error| error.to_string())?
        .to_be_bytes();
    let mut bytes = vec![length[1], length[2], length[3], kind, flags];
    bytes.extend_from_slice(&stream.to_be_bytes());
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

async fn next_frame(stream: &mut TcpStream) -> Result<(u8, u8, Vec<u8>), std::io::Error> {
    let mut header = [0_u8; 9];
    stream.read_exact(&mut header).await?;
    let length = u32::from_be_bytes([0, header[0], header[1], header[2]]);
    let mut payload = vec![0_u8; usize::try_from(length).unwrap_or(usize::MAX)];
    stream.read_exact(&mut payload).await?;
    Ok((header[3], header[4], payload))
}

/// An HTTP/2 client that completed the handshake and holds a request open that it never finishes, and that
/// never answers a ping again: the node has read the request when it answered the ping sent after it.
async fn client_that_ignores_the_shutdown(address: SocketAddr) -> Result<TcpStream, String> {
    let io = |error: std::io::Error| error.to_string();
    let mut stream = TcpStream::connect(address).await.map_err(io)?;
    stream.write_all(H2_PREFACE).await.map_err(io)?;
    stream
        .write_all(&h2_frame(FRAME_SETTINGS, 0, 0, &[])?)
        .await
        .map_err(io)?;
    let headers = [&[0x83_u8, 0x86, 0x84, 0x01, 0x04][..], b"node"].concat();
    stream
        .write_all(&h2_frame(FRAME_HEADERS, FLAG_END_HEADERS, 1, &headers)?)
        .await
        .map_err(io)?;
    stream
        .write_all(&h2_frame(FRAME_PING, 0, 0, &PING_TOKEN)?)
        .await
        .map_err(io)?;
    loop {
        let (kind, flags, payload) = next_frame(&mut stream).await.map_err(io)?;
        if kind == FRAME_PING && flags & FLAG_ACK != 0 && payload == PING_TOKEN {
            return Ok(stream);
        }
    }
}

/// Reads `stream` until the node ended it, past the frames it still sends.
async fn until_ended_by_the_node(stream: &mut TcpStream) {
    while next_frame(stream).await.is_ok() {}
}

/// A node on `drain_timeout` and `shutdown_grace`, driven on the current runtime: the ports it bound, the
/// signal that tells it to shut down, and the signal that it returned.
struct Running {
    ports: BoundPorts,
    tell_to_stop: oneshot::Sender<()>,
    returned: oneshot::Receiver<Result<(), String>>,
}

async fn run_around<Body, Around>(drain_timeout: u64, shutdown_grace: u64, around: Body) -> Ok
where
    Body: FnOnce(Running) -> Around,
    Around: Future<Output = Ok>,
{
    let mut settings = DevSettings::built_in().on_free_ports();
    settings.config.node.drain_timeout = ConfigDuration::from_secs(drain_timeout);
    settings.config.node.shutdown_grace = ConfigDuration::from_secs(shutdown_grace);
    let (embedding, bound) = Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)));
    let (tell_to_stop, stop_told) = oneshot::channel::<()>();
    let (tell_returned, returned) = oneshot::channel();
    let node = async {
        let ended = dev_embedded(&settings, embedding, async {
            drop(stop_told.await);
        })
        .await
        .map_err(|abort| abort.to_string());
        drop(tell_returned.send(ended));
    };
    let driving = async {
        let ports = bound
            .await
            .map_err(|_never_ready| "the node never reported its ports".to_owned())?;
        around(Running {
            ports,
            tell_to_stop,
            returned,
        })
        .await
    };
    let ((), driven) = tokio::join!(node, driving);
    driven
}

impl Running {
    /// Tells the node to shut down, and returns how long it took, on the paused clock, to return.
    async fn shut_down_and_wait(self) -> Result<Duration, String> {
        let started = Instant::now();
        self.tell_to_stop
            .send(())
            .map_err(|()| "the node was gone before it was told to shut down".to_owned())?;
        self.returned
            .await
            .map_err(|_dropped| "the node ended without saying so".to_owned())??;
        Ok(started.elapsed())
    }
}

#[test]
fn a_client_on_the_data_port_and_one_on_the_control_port_that_ignore_the_shutdown_are_cut_at_the_drain_timeout_while_the_runtime_lives()
-> Ok {
    on_paused_runtime("the data and control ports", || {
        run_around(SHORT, LONG, |node| async move {
            let data = node.ports.listener("dev").ok_or("no data listener")?;
            let control = node.ports.control.ok_or("no control port")?;
            let mut on_data = client_that_ignores_the_shutdown(data).await?;
            let mut on_control = client_that_ignores_the_shutdown(control).await?;

            let took = node.shut_down_and_wait().await?;

            until_ended_by_the_node(&mut on_data).await;
            until_ended_by_the_node(&mut on_control).await;
            assert_eq!(
                took,
                Duration::from_secs(SHORT),
                "the node returns at the drain timeout and not a moment after"
            );
            Ok(())
        })
    })
}

#[test]
fn a_client_on_the_ops_port_that_ignores_the_shutdown_is_cut_at_the_shutdown_grace_while_the_runtime_lives()
-> Ok {
    on_paused_runtime("the ops port", || {
        run_around(LONG, SHORT, |node| async move {
            let mut on_ops = client_that_ignores_the_shutdown(node.ports.ops).await?;

            let took = node.shut_down_and_wait().await?;

            until_ended_by_the_node(&mut on_ops).await;
            assert_eq!(
                took,
                Duration::from_secs(SHORT),
                "the ops port is cut at the shutdown grace, which starts when the drain of a node without \
                 data connections has ended at once"
            );
            Ok(())
        })
    })
}
