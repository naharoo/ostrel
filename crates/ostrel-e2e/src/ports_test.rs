use std::collections::BTreeSet;
use std::net::TcpListener;

use super::*;

#[test]
fn allocated_ports_are_three_different_ports() {
    let ports = Ports::allocate().expect("loopback ports are available");

    let distinct: BTreeSet<u16> = ports.all().into_iter().collect();
    assert_eq!(distinct.len(), 3, "{ports:?}");
}

#[test]
fn allocated_ports_are_free_to_bind_once_allocated() {
    let ports = Ports::allocate().expect("loopback ports are available");

    for port in ports.all() {
        TcpListener::bind(("127.0.0.1", port)).expect("an allocated port is released");
    }
}

#[test]
fn two_allocations_in_a_row_do_not_hand_out_one_port_twice_while_the_first_is_bound() {
    let first = Ports::allocate().expect("loopback ports are available");
    let held: Vec<_> = first
        .all()
        .into_iter()
        .map(|port| TcpListener::bind(("127.0.0.1", port)).expect("the first ports are free"))
        .collect();

    let second = Ports::allocate().expect("loopback ports are available");

    for port in second.all() {
        assert!(!first.all().contains(&port), "{port} is handed out twice");
    }
    drop(held);
}

fn line(port: &str, listener: Option<&str>, address: &str) -> String {
    let listener = listener.map_or_else(String::new, |name| format!(r#","listener":"{name}""#));
    format!(
        r#"{{"level":"INFO","msg":"this node bound a port","port":"{port}"{listener},"address":"{address}"}}"#
    )
}

fn all_three() -> Vec<String> {
    vec![
        line("ops", None, "127.0.0.1:7004"),
        line("control", None, "127.0.0.1:7003"),
        line("listener", Some("internal"), "127.0.0.1:7001"),
    ]
}

#[test]
fn the_ports_a_node_logged_are_the_ports_it_bound() {
    assert_eq!(
        Ports::bound_in(&all_three(), "internal"),
        Some(Ports {
            data: 7001,
            control: 7003,
            ops: 7004
        })
    );
}

#[test]
fn a_node_that_logged_only_some_of_its_ports_has_not_bound_them_all() {
    for missing in 0..3 {
        let mut lines = all_three();
        lines.remove(missing);

        assert_eq!(
            Ports::bound_in(&lines, "internal"),
            None,
            "without line {missing}"
        );
    }
}

#[test]
fn another_listener_s_port_is_not_the_data_port() {
    let mut lines = all_three();
    lines.push(line("listener", Some("elsewhere"), "127.0.0.1:7009"));

    assert_eq!(
        Ports::bound_in(&lines, "elsewhere").map(|ports| ports.data),
        None
    );
    assert_eq!(
        Ports::bound_in(&lines, "internal").map(|ports| ports.data),
        Some(7001)
    );
}

#[test]
fn lines_that_are_not_bound_port_lines_are_ignored() {
    let mut lines = vec![
        "not json".to_owned(),
        r#"{"msg":"this node is ready"}"#.to_owned(),
        r#"{"msg":"this node bound a port","port":"ops","address":"not an address"}"#.to_owned(),
    ];
    lines.extend(all_three());

    assert_eq!(
        Ports::bound_in(&lines, "internal"),
        Some(Ports {
            data: 7001,
            control: 7003,
            ops: 7004
        })
    );
}

#[test]
fn a_port_that_stays_to_be_chosen_by_the_node_is_port_zero() {
    assert_eq!(
        Ports::ANY,
        Ports {
            data: 0,
            control: 0,
            ops: 0
        }
    );
}
