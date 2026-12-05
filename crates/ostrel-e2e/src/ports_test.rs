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
