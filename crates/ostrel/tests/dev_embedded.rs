//! A dev node a program runs inside itself: the ports it bound, which are the only way to reach it when it
//! asked for free ones, the clock it reads, and that it lets its ports go when it stops.

use std::error::Error;
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

use ostrel::dev::settings::DevSettings;
use ostrel::node::StartupAbort;
use ostrel::node::embedding::{BoundPorts, Embedding, dev_embedded};
use ostrel::node::serving::BindFailed;
use ostrel_backend::ManualClock;
use ostrel_proto::identifiers::Ts;
use tokio::net::TcpStream;
use tokio::sync::oneshot;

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

async fn accepting(address: SocketAddr) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_millis(500), TcpStream::connect(address)).await,
        Ok(Ok(_connection))
    )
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
        assert!(accepting(address).await, "{address} does not accept");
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
async fn a_stopped_embedded_node_lets_its_ports_go() -> Ok {
    let node = Embedded::start().await?;
    let ports = node.ports.clone();
    let data = ports
        .listener("dev")
        .ok_or("the dev listener is reported")?;
    let control = ports.control.ok_or("the control port is reported")?;

    node.stop().await??;

    for address in [data, control, ports.ops] {
        assert!(!accepting(address).await, "{address} still accepts");
    }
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

/// A shutdown that is not yet asked for when the node starts, and is asked for at the `nth` time the node
/// looks at it: it wakes itself until then, so that polling it is how a node finds out.
fn asked_at_poll(nth: u32) -> impl std::future::Future<Output = ()> {
    let mut polled = 0_u32;
    std::future::poll_fn(move |cx| {
        polled += 1;
        if polled >= nth {
            std::task::Poll::Ready(())
        } else {
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    })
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

#[tokio::test(flavor = "multi_thread")]
async fn an_embedded_node_stops_at_the_next_step_of_its_start_wherever_the_shutdown_is_asked_for()
-> Ok {
    for nth in 1..=4 {
        let settings = DevSettings::built_in().on_free_ports();
        let (embedding, bound) = Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)));

        let ended = tokio::time::timeout(
            PATIENCE,
            Box::pin(dev_embedded(&settings, embedding, asked_at_poll(nth))),
        )
        .await
        .map_err(|_stalled| format!("a node asked to stop at poll {nth} kept starting"))?;

        assert_eq!(
            ended.map_err(|abort| abort.to_string()),
            Ok(()),
            "poll {nth}"
        );
        assert!(
            bound.await.is_err(),
            "a node asked to stop at poll {nth} became ready"
        );
    }
    Ok(())
}
