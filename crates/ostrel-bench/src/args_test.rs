use std::path::Path;

use crate::args::{ArgsError, Backends, Options};

fn parse(args: &[&str]) -> Result<Options, ArgsError> {
    Options::parse(
        args.iter().map(|arg| (*arg).to_owned()),
        Path::new("/target/release"),
    )
}

#[test]
fn no_arguments_run_everything_on_both_backends_with_the_binaries_beside_the_harness() {
    assert_eq!(
        parse(&[]).unwrap(),
        Options {
            node_binary: "/target/release/ostrel-e2e-node".into(),
            responder_binary: "/target/release/ostrel-e2e-responder".into(),
            backends: Backends::Both,
            only: Vec::new(),
            calls: 2_000,
            poll_ms: None,
            watch_connections: 20,
        }
    );
}

#[test]
fn every_flag_sets_its_option() {
    let options = parse(&[
        "--node-binary",
        "/a/node",
        "--responder-binary",
        "/a/responder",
        "--backend",
        "memory",
        "--only",
        "unary",
        "--only",
        "retry",
        "--calls",
        "50",
        "--poll-ms",
        "5",
        "--watch-connections",
        "1",
    ])
    .unwrap();

    assert_eq!(
        options,
        Options {
            node_binary: "/a/node".into(),
            responder_binary: "/a/responder".into(),
            backends: Backends::Memory,
            only: vec!["unary".to_owned(), "retry".to_owned()],
            calls: 50,
            poll_ms: Some(5),
            watch_connections: 1,
        }
    );
}

#[test]
fn each_backend_name_is_read() {
    assert_eq!(
        parse(&["--backend", "redis"]).unwrap().backends,
        Backends::Redis
    );
    assert_eq!(
        parse(&["--backend", "both"]).unwrap().backends,
        Backends::Both
    );
}

#[test]
fn an_unknown_flag_is_refused_by_name() {
    assert_eq!(
        parse(&["--fast", "yes"]),
        Err(ArgsError::Unknown("--fast".to_owned()))
    );
}

#[test]
fn a_flag_without_a_value_is_refused_by_name() {
    assert_eq!(
        parse(&["--calls"]),
        Err(ArgsError::NoValue("--calls".to_owned()))
    );
}

#[test]
fn a_call_count_that_is_not_a_number_is_refused() {
    assert_eq!(
        parse(&["--calls", "many"]),
        Err(ArgsError::NotANumber {
            flag: "--calls",
            value: "many".to_owned()
        })
    );
}

#[test]
fn a_call_count_of_zero_is_refused() {
    assert_eq!(parse(&["--calls", "0"]), Err(ArgsError::NoCalls));
}

#[test]
fn an_unknown_backend_is_refused_by_name() {
    assert_eq!(
        parse(&["--backend", "etcd"]),
        Err(ArgsError::UnknownBackend("etcd".to_owned()))
    );
}

#[test]
fn a_poll_interval_that_is_not_a_number_is_refused() {
    assert_eq!(
        parse(&["--poll-ms", "fast"]),
        Err(ArgsError::NotANumber {
            flag: "--poll-ms",
            value: "fast".to_owned()
        })
    );
}

#[test]
fn a_poll_interval_of_zero_is_refused() {
    assert_eq!(parse(&["--poll-ms", "0"]), Err(ArgsError::NoPoll));
}

#[test]
fn a_connection_count_that_is_not_a_number_is_refused() {
    assert_eq!(
        parse(&["--watch-connections", "many"]),
        Err(ArgsError::NotANumber {
            flag: "--watch-connections",
            value: "many".to_owned()
        })
    );
}

#[test]
fn a_connection_count_of_zero_is_refused() {
    assert_eq!(
        parse(&["--watch-connections", "0"]),
        Err(ArgsError::NoConnections)
    );
}
