//! A dev node a program runs inside itself: the ports it bound, which are the only way to reach it when it
//! asked for free ones, the clock it reads, and that it lets its ports go when it stops.

use std::error::Error;
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

use ostrel::dev::settings::DevSettings;
use ostrel::node::embedding::{BoundPorts, Embedding, dev_embedded};
use ostrel::node::serving::BindFailed;
use ostrel::node::{StartStep, StartupAbort};
use ostrel_backend::{Backend as _, ManualClock};
use ostrel_gateway_proto::identifiers::Ts;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tracing::instrument::WithSubscriber as _;

#[path = "common/captured.rs"]
mod captured;
#[path = "common/ports.rs"]
mod ports;

use captured::Captured;

/// A logger that writes the lines of a node to `logs`.
fn logger_of(logs: &Captured) -> impl tracing::Subscriber + Send + Sync + 'static {
    ostrel::telemetry::json_subscriber(tracing_subscriber::filter::LevelFilter::INFO, logs.clone())
}

type Ok = Result<(), Box<dyn Error>>;

const PATIENCE: Duration = Duration::from_secs(20);

struct Embedded {
    ports: BoundPorts,
    stop: oneshot::Sender<()>,
    node: std::thread::JoinHandle<Result<(), StartupAbort>>,
}

impl Embedded {
    async fn start() -> Result<Self, Box<dyn Error>> {
        let clock = Arc::new(ManualClock::new(Ts::UNIX_EPOCH));
        let (embedding, bound) = Embedding::on(clock);
        let (stop, stopped) = oneshot::channel::<()>();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let node = std::thread::spawn(move || {
            let settings = DevSettings::built_in().on_free_ports();
            runtime.block_on(dev_embedded(&settings, embedding, async move {
                let _asked = stopped.await;
            }))
        });
        let ports = tokio::time::timeout(PATIENCE, bound)
            .await
            .map_err(|_stalled| "the node did not report its ports in time")??;
        Ok(Self { ports, stop, node })
    }

    async fn stop(self) -> Result<Result<(), StartupAbort>, Box<dyn Error>> {
        let _asked = self.stop.send(());
        let joined = tokio::task::spawn_blocking(move || self.node.join());
        let ended = tokio::time::timeout(PATIENCE, joined)
            .await
            .map_err(|_stalled| "the node did not stop in time")??;
        ended.map_err(|_panicked| "the node panicked".into())
    }
}

/// Whether something accepts connections at `address`. A refusal is the answer "no"; any other failure,
/// including taking longer than [`PATIENCE`], is a failure of the test.
async fn accepting(address: SocketAddr) -> Result<bool, Box<dyn Error>> {
    match tokio::time::timeout(PATIENCE, TcpStream::connect(address)).await {
        Ok(Ok(_connection)) => Ok(true),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused => Ok(false),
        Ok(Err(error)) => Err(format!("{address} neither accepted nor refused: {error}").into()),
        Err(_stalled) => {
            Err(format!("{address} neither accepted nor refused within {PATIENCE:?}").into())
        }
    }
}

async fn readyz(address: SocketAddr) -> Result<(u16, String), Box<dyn Error>> {
    let answer = reqwest::get(format!("http://{address}/readyz")).await?;
    Ok((answer.status().as_u16(), answer.text().await?))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_embedded_node_serves_every_port_it_reports_on_loopback() -> Ok {
    let node = Embedded::start().await?;
    let ports = node.ports.clone();

    let data = ports
        .listener("dev")
        .ok_or("the dev listener is reported")?;
    let control = ports.control.ok_or("the control port is reported")?;
    assert_eq!(readyz(ports.ops).await?, (200, "ok".to_owned()));
    for address in [data, control, ports.ops] {
        assert!(address.ip().is_loopback(), "{address} is no loopback");
        assert_ne!(address.port(), 0);
        assert!(accepting(address).await?, "{address} does not accept");
    }
    assert_eq!(
        node.stop().await?.map_err(|abort| abort.to_string()),
        Ok(())
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_embedded_nodes_at_once_take_different_ports() -> Ok {
    let (first, second) = tokio::join!(Embedded::start(), Embedded::start());
    let (first, second) = (first?, second?);

    let taken = |node: &Embedded| {
        [
            node.ports.listener("dev"),
            node.ports.control,
            Some(node.ports.ops),
        ]
    };
    for port in taken(&first) {
        assert!(!taken(&second).contains(&port), "{port:?} is taken twice");
    }
    assert_eq!(readyz(first.ports.ops).await?, (200, "ok".to_owned()));
    assert_eq!(readyz(second.ports.ops).await?, (200, "ok".to_owned()));
    first.stop().await??;
    second.stop().await??;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_embedded_node_ends_the_connections_it_served_and_its_thread_and_runtime_with_them()
-> Ok {
    let node = Embedded::start().await?;
    let mut connection = TcpStream::connect(node.ports.ops).await?;
    connection
        .write_all(b"GET /readyz HTTP/1.1\r\nHost: node\r\n\r\n")
        .await?;
    let mut answer = Vec::new();
    tokio::time::timeout(PATIENCE, async {
        let mut chunk = [0_u8; 256];
        while !answer.ends_with(b"\r\n\r\nok") {
            let read = connection.read(&mut chunk).await?;
            if read == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
            }
            answer.extend_from_slice(&chunk[..read]);
        }
        Ok(())
    })
    .await
    .map_err(|_stalled| "the ops port did not answer the probe")??;

    node.stop().await??;

    let mut rest = Vec::new();
    let ended = tokio::time::timeout(PATIENCE, connection.read_to_end(&mut rest))
        .await
        .map_err(|_stalled| "a connection the stopped node served stayed open")??;
    assert_eq!(
        (ended, rest),
        (0, Vec::new()),
        "the ops connection that had been answered ends without another byte"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_embedded_node_that_cannot_bind_a_port_aborts_and_reports_no_ports() -> Ok {
    let taken = TcpListener::bind("127.0.0.1:0")?;
    let busy = taken.local_addr()?;
    let mut settings = DevSettings::built_in().on_free_ports();
    settings.config.ops.bind = busy.to_string().parse()?;
    let (embedding, bound) = Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)));

    let aborted = Box::pin(dev_embedded(&settings, embedding, std::future::pending())).await;

    let Err(StartupAbort::Bind(BindFailed { address, source })) = aborted else {
        return Err(format!("expected a bind failure, got {aborted:?}").into());
    };
    assert_eq!(address, busy.to_string());
    assert_eq!(source.kind(), std::io::ErrorKind::AddrInUse);
    assert!(
        bound.await.is_err(),
        "a node that never started reported its ports"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_embedded_node_on_a_bind_that_is_not_loopback_refuses_to_start_and_binds_nothing() -> Ok
{
    let mut settings = DevSettings::built_in().on_free_ports();
    settings.config.ops.bind = "0.0.0.0:0".parse()?;
    let (embedding, bound) = Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)));

    let aborted = tokio::time::timeout(
        PATIENCE,
        Box::pin(dev_embedded(&settings, embedding, std::future::pending())),
    )
    .await
    .map_err(|_stalled| "a node on a public address kept running")?;

    let Err(abort) = aborted else {
        return Err("a node on a public address started".into());
    };
    assert_eq!(
        abort.to_string(),
        "`ops.bind` is `0.0.0.0:0`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
    );
    assert!(
        bound.await.is_err(),
        "a node that refused to start reported its ports"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_embedded_node_whose_shutdown_was_asked_for_before_it_started_ends_without_being_ready()
-> Ok {
    let settings = DevSettings::built_in().on_free_ports();
    let (embedding, bound) = Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)));

    let ended = tokio::time::timeout(
        PATIENCE,
        Box::pin(dev_embedded(&settings, embedding, std::future::ready(()))),
    )
    .await
    .map_err(|_stalled| "a node that was asked to stop kept starting")?;

    assert_eq!(ended.map_err(|abort| abort.to_string()), Ok(()));
    assert!(
        bound.await.is_err(),
        "a node that was stopped while it started was never ready"
    );
    Ok(())
}

const STOPPED: &str = "this node was stopped while it started";
const GAVE_UP: &str = "this node gave its lease up";
const READY: &str = "this node is ready";
const BOUND: &str = "this node bound a port";
const LISTENS: &str = "this node listens on a port";
const SERVES: &str = "this node serves a port";

fn count_of(lines: &[serde_json::Value], msg: &str) -> usize {
    lines.iter().filter(|line| line["msg"] == msg).count()
}

/// Waits, on a condition, until every task spawned on this runtime has ended: whatever the node still had to
/// log or let go of when it stopped is done, so that its absence can be read.
async fn until_no_task_is_alive() -> Ok {
    let idle = async {
        while tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
            > 0
        {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(PATIENCE, idle)
        .await
        .map_err(|_stalled| "a task of the stopped node never ended".into())
}

/// The ports a start has bound when it stops at `step`: the ops port, then the control port, then the data
/// listeners, of which the built-in dev config has two. A `match` without a wildcard, so that a step added to
/// the start is a step this test must place.
fn bound_before(step: StartStep) -> (bool, bool, usize) {
    match step {
        StartStep::Config
        | StartStep::ClientAuth
        | StartStep::Backend
        | StartStep::Lease
        | StartStep::Contracts
        | StartStep::Housekeeping
        | StartStep::Ops => (false, false, 0),
        StartStep::Control => (true, false, 0),
        StartStep::Listener => (true, true, 0),
        StartStep::Listening => (true, true, 2),
    }
}

/// Whether the start has taken its lease when it stops at `step`.
fn lease_taken_before(step: StartStep) -> bool {
    match step {
        StartStep::Config | StartStep::ClientAuth | StartStep::Backend | StartStep::Lease => false,
        StartStep::Contracts
        | StartStep::Housekeeping
        | StartStep::Ops
        | StartStep::Control
        | StartStep::Listener
        | StartStep::Listening => true,
    }
}

#[test]
fn every_step_of_a_start_is_listed_in_the_order_the_start_takes_them() {
    assert_eq!(StartStep::ALL.len(), 10);
    assert!(
        StartStep::ALL.windows(2).all(|pair| pair[0] < pair[1]),
        "{:?}",
        StartStep::ALL
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_embedded_node_stops_at_every_step_of_its_start_having_given_back_what_it_took_and_served_nothing_beyond_ops()
-> Ok {
    for step in StartStep::ALL {
        let settings = DevSettings::built_in().on_free_ports();
        let (embedding, mut bound) = Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)));
        let logs = Captured::default();
        let mut node = Box::pin(
            dev_embedded(
                &settings,
                embedding.stopping_at(step),
                std::future::pending(),
            )
            .with_subscriber(logger_of(&logs)),
        );

        let ended = tokio::time::timeout(PATIENCE, async {
            tokio::select! {
                biased;
                ended = &mut node => Ok(ended),
                ports = &mut bound => Err(format!("the node was ready although it was asked to stop at {step:?}: {ports:?}")),
            }
        })
        .await
        .map_err(|_stalled| format!("a node asked to stop at {step:?} kept starting"))??;

        assert_eq!(ended.map_err(|abort| abort.to_string()), Ok(()), "{step:?}");
        assert!(
            bound.await.is_err(),
            "a node stopped at {step:?} reported its ports"
        );
        until_no_task_is_alive().await?;
        let lines = logs.lines();
        assert_eq!(count_of(&lines, STOPPED), 1, "{step:?}");
        assert_eq!(count_of(&lines, READY), 0, "{step:?}");
        let (ops, control, listeners) = bound_before(step);
        assert_eq!(
            (
                logs.port("ops").is_some(),
                logs.port("control").is_some(),
                logs.port("listener").is_some()
            ),
            (ops, control, listeners > 0),
            "the ports bound by a start stopped at {step:?}"
        );
        assert_eq!(
            count_of(&lines, BOUND),
            usize::from(ops) + usize::from(control) + listeners,
            "{step:?}"
        );
        assert_eq!(
            (count_of(&lines, LISTENS), count_of(&lines, SERVES)),
            (usize::from(ops), usize::from(ops)),
            "only the ops port listens and serves in a start stopped at {step:?}"
        );
        assert_eq!(
            count_of(&lines, GAVE_UP),
            usize::from(lease_taken_before(step)),
            "the lease given back by a start stopped at {step:?}"
        );
        let stopped_at = lines
            .iter()
            .rposition(|line| line["msg"] == STOPPED)
            .ok_or("the stop was not logged")?;
        assert_eq!(
            lines.len() - 1,
            stopped_at,
            "something was logged after the stop of a start stopped at {step:?}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_asked_for_once_the_ops_port_is_bound_stops_the_start_at_the_next_check() -> Ok {
    let settings = DevSettings::built_in().on_free_ports();
    let (embedding, bound) = Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)));
    let logs = Captured::default();
    let asked = std::future::poll_fn(|_cx| {
        if logs.port("ops").is_some() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    });

    let ended = tokio::time::timeout(
        PATIENCE,
        Box::pin(dev_embedded(&settings, embedding, asked)).with_subscriber(logger_of(&logs)),
    )
    .await
    .map_err(|_stalled| "a node that was asked to stop kept starting")?;

    assert_eq!(ended.map_err(|abort| abort.to_string()), Ok(()));
    assert!(bound.await.is_err(), "the stopped node was never ready");
    let lines = logs.lines();
    assert_eq!(count_of(&lines, BOUND), 1, "only the ops port was bound");
    assert_eq!(count_of(&lines, GAVE_UP), 1);
    assert_eq!(count_of(&lines, STOPPED), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_embedded_node_that_is_stopped_while_it_starts_reports_the_audit_record_the_backend_never_appended()
-> Ok {
    let memory = ostrel_backend_memory::MemoryBackend::new(Arc::new(ostrel_backend::SystemClock));
    memory.migrate(ostrel_backend::LAYOUT_VERSION).await?;
    let faulty = ostrel_backend::conformance::FaultyBackend::new(memory);
    let appends = faulty.faults().hold_audit_appends();
    let (embedding, _bound) = Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)));
    let embedding = embedding
        .stopping_at(StartStep::Contracts)
        .decorating(Box::new(move |_opened| Box::new(faulty)));
    let logs = Captured::default();
    let settings = DevSettings::built_in().on_free_ports();

    let ended = dev_embedded(&settings, embedding, std::future::pending())
        .with_subscriber(logger_of(&logs))
        .await;

    assert_eq!(ended.map_err(|abort| abort.to_string()), Ok(()));
    assert_eq!(appends.calls(), 1);
    assert!(
        logs.lines().iter().any(|line| {
            ports::says(
                line,
                "the audit record was not stored in the Backend; its log line is its only copy",
            ) && line.get("action").and_then(serde_json::Value::as_str) == Some("node.started")
                && line.get("error").and_then(serde_json::Value::as_str)
                    == Some("the node stopped before the Backend answered")
        }),
        "{:?}",
        logs.lines()
    );
    Ok(())
}
