use std::time::Duration;

use ostrel_backend::ManualClock;
use ostrel_gateway_proto::identifiers::Ts;

use super::*;

fn address(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

fn embedding() -> (Embedding, oneshot::Receiver<BoundPorts>) {
    Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)))
}

#[tokio::test]
async fn an_embedding_reports_every_port_it_was_told_of_when_the_node_is_ready() {
    let (mut embedding, bound) = embedding();

    embedding.note(Port::Ops, address(7004));
    embedding.note(Port::Control, address(7003));
    embedding.note(Port::Listener("dev"), address(7001));
    embedding.note(Port::Listener("second"), address(7002));
    embedding.report();

    let ports = bound.await.expect("the ports are reported");
    assert_eq!(ports.ops, address(7004));
    assert_eq!(ports.control, Some(address(7003)));
    assert_eq!(ports.listener("dev"), Some(address(7001)));
    assert_eq!(ports.listener("second"), Some(address(7002)));
}

#[tokio::test]
async fn bound_ports_know_no_listener_the_config_did_not_name() {
    let (mut embedding, bound) = embedding();
    embedding.note(Port::Ops, address(7004));
    embedding.report();

    let ports = bound.await.expect("the ports are reported");

    assert_eq!(ports.listener("internal"), None);
    assert_eq!(ports.control, None);
}

#[tokio::test]
async fn an_embedding_that_never_reports_closes_its_receiver() {
    let (mut embedding, bound) = embedding();
    embedding.note(Port::Ops, address(7004));

    drop(embedding);

    assert!(bound.await.is_err());
}

#[test]
fn an_embedding_whose_receiver_was_dropped_reports_to_nobody_and_does_not_fail() {
    let (mut embedding, bound) = embedding();
    drop(bound);

    embedding.note(Port::Ops, address(7004));
    embedding.report();
}

#[test]
fn an_embedding_hands_the_node_the_clock_it_was_given() {
    let start = Ts::try_from(1_700_000_000_000_000_i64).expect("a backend time");
    let clock = Arc::new(ManualClock::new(start));
    let (embedding, _bound) = Embedding::on(Arc::clone(&clock) as Arc<dyn Clock>);

    clock
        .advance(Duration::from_secs(5))
        .expect("the clock moves forward");

    assert_eq!(
        embedding.clock().now(),
        Ts::try_from(1_700_000_005_000_000_i64).expect("a backend time")
    );
}

#[tokio::test]
async fn an_embedding_that_was_told_of_no_ops_port_reports_nothing() {
    let (mut embedding, bound) = embedding();
    embedding.note(Port::Control, address(7003));

    embedding.report();

    assert!(bound.await.is_err());
}
