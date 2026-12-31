use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_values::NodeId;

use super::seats::counted_in;

#[test]
fn the_seats_of_a_node_show_the_reservations_they_refused_on_its_metrics() {
    let metrics = Metrics::new(
        NodeId::generate(),
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    );
    let seats = counted_in(&metrics);
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
    let group: GroupName = "eu".parse().unwrap();

    assert!(seats.reserve(&op, &group).is_none());

    let shown = metrics.render().lines().any(|line| {
        line.starts_with("ostrel_dispatch_local_refusals_total{")
            && line.contains("reason=\"no_seat\"")
            && line.ends_with(" 1")
    });
    assert!(shown, "{}", metrics.render());
}
