use super::*;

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
fn the_data_port_is_the_one_of_the_listener_asked_for() {
    let mut lines = all_three();
    lines.push(line("listener", Some("elsewhere"), "127.0.0.1:7009"));

    assert_eq!(
        Ports::bound_in(&lines, "elsewhere").map(|ports| ports.data),
        Some(7009)
    );
    assert_eq!(Ports::bound_in(&lines, "missing"), None);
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

#[test]
fn the_port_of_a_named_listener_is_the_one_the_node_logged_for_that_name() {
    let mut lines = all_three();
    lines.push(line("listener", Some("public"), "127.0.0.1:7002"));

    assert_eq!(Ports::listener_in(&lines, "public"), Some(7002));
    assert_eq!(Ports::listener_in(&lines, "internal"), Some(7001));
    assert_eq!(Ports::listener_in(&lines, "other"), None);
}
