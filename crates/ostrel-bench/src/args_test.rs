use std::path::Path;

use crate::args::{ArgsError, Backends, Options};
use crate::claim_cost::CountError;
use crate::selection::UnknownBenchmark;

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
            node_binary: "/target/release/ostrel".into(),
            responder_binary: "/target/release/ostrel-e2e-responder".into(),
            backends: Backends::Both,
            only: Vec::new(),
            calls: 2_000,
            poll_ms: None,
            heartbeat_ms: None,
            backend_latency_ms: None,
            watch_connections: 20,
            runs: 5,
            connections: 20_000,
            responders: 1,
            running_attempts: vec![1_000, 10_000],
            profile: None,
            remote: None,
            shards: 1,
            shard_vcpus: None,
            group_limit: None,
            redis_pool_size: None,
        }
    );
}

#[test]
fn the_running_attempts_of_the_claim_cost_come_from_the_flag_in_the_order_given() {
    assert_eq!(
        parse(&["--running-attempts", "5,20"])
            .unwrap()
            .running_attempts,
        [5, 20]
    );
    assert_eq!(
        parse(&["--running-attempts", "7"])
            .unwrap()
            .running_attempts,
        [7]
    );
}

#[test]
fn a_count_of_zero_running_attempts_is_refused_because_that_row_is_always_measured() {
    let error = parse(&["--running-attempts", "5,0"]).unwrap_err();

    assert_eq!(error, ArgsError::RunningAttempts(CountError::Zero));
    assert_eq!(
        error.to_string(),
        "`--running-attempts` has a zero: the row with no running attempt is always measured, name only the counts above it"
    );
}

#[test]
fn a_negative_count_of_running_attempts_is_refused_with_its_message() {
    let error = parse(&["--running-attempts", "-5"]).unwrap_err();

    assert_eq!(
        error,
        ArgsError::RunningAttempts(CountError::Negative("-5".to_owned()))
    );
    assert_eq!(
        error.to_string(),
        "`--running-attempts` has -5: a count of running attempts cannot be negative"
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
        "--heartbeat-ms",
        "1000",
        "--backend-latency-ms",
        "5",
        "--watch-connections",
        "1",
        "--runs",
        "3",
        "--connections",
        "400",
        "--responders",
        "4",
        "--running-attempts",
        "5,20",
        "--profile",
        "/a/profiles",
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
            heartbeat_ms: Some(1000),
            backend_latency_ms: Some(5),
            watch_connections: 1,
            runs: 3,
            connections: 400,
            responders: 4,
            running_attempts: vec![5, 20],
            profile: Some("/a/profiles".into()),
            remote: None,
            shards: 1,
            shard_vcpus: None,
            group_limit: None,
            redis_pool_size: None,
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
fn a_heartbeat_interval_that_is_not_a_number_is_refused() {
    assert_eq!(
        parse(&["--heartbeat-ms", "often"]),
        Err(ArgsError::NotANumber {
            flag: "--heartbeat-ms",
            value: "often".to_owned()
        })
    );
}

#[test]
fn a_heartbeat_interval_of_zero_is_refused() {
    assert_eq!(parse(&["--heartbeat-ms", "0"]), Err(ArgsError::NoHeartbeat));
}

#[test]
fn a_backend_latency_that_is_not_a_number_is_refused() {
    assert_eq!(
        parse(&["--backend-latency-ms", "slow"]),
        Err(ArgsError::NotANumber {
            flag: "--backend-latency-ms",
            value: "slow".to_owned()
        })
    );
}

#[test]
fn a_backend_latency_of_zero_is_refused() {
    assert_eq!(
        parse(&["--backend-latency-ms", "0"]),
        Err(ArgsError::NoLatency)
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

#[test]
fn a_run_count_that_is_not_a_number_is_refused() {
    for value in ["abc", "-1", "2.5", ""] {
        assert_eq!(
            parse(&["--runs", value]),
            Err(ArgsError::NotANumber {
                flag: "--runs",
                value: value.to_owned()
            }),
            "{value:?}"
        );
    }
}

#[test]
fn a_run_count_of_zero_is_refused_with_its_message() {
    let error = parse(&["--runs", "0"]).unwrap_err();

    assert_eq!(error, ArgsError::NoRuns);
    assert_eq!(
        error.to_string(),
        "`--runs` is zero: a benchmark needs at least one run"
    );
}

#[test]
fn one_run_is_a_count() {
    assert_eq!(parse(&["--runs", "1"]).unwrap().runs, 1);
}

#[test]
fn a_connections_count_that_is_not_a_number_is_refused() {
    assert_eq!(
        parse(&["--connections", "lots"]),
        Err(ArgsError::NotANumber {
            flag: "--connections",
            value: "lots".to_owned()
        })
    );
}

#[test]
fn a_connections_count_of_zero_is_refused_with_its_message() {
    let error = parse(&["--connections", "0"]).unwrap_err();

    assert_eq!(error, ArgsError::NoConnectionsToOpen);
    assert_eq!(
        error.to_string(),
        "`--connections` is zero: the benchmark that opens connections needs at least one"
    );
}

#[test]
fn a_responder_count_that_is_not_a_number_is_refused() {
    assert_eq!(
        parse(&["--responders", "some"]),
        Err(ArgsError::NotANumber {
            flag: "--responders",
            value: "some".to_owned()
        })
    );
}

#[test]
fn a_responder_count_of_zero_is_refused_with_its_message() {
    let error = parse(&["--responders", "0"]).unwrap_err();

    assert_eq!(error, ArgsError::NoResponders);
    assert_eq!(
        error.to_string(),
        "`--responders` is zero: a call needs a Responder to serve it"
    );
}

#[test]
fn one_responder_is_a_count() {
    assert_eq!(parse(&["--responders", "1"]).unwrap().responders, 1);
}

#[test]
fn an_only_that_names_no_benchmark_is_refused_at_parse_time_with_the_name() {
    assert_eq!(
        parse(&["--only", "unary", "--only", "stormy"]),
        Err(ArgsError::UnknownBenchmark(UnknownBenchmark {
            name: "stormy".to_owned()
        }))
    );
    assert_eq!(
        parse(&["--only", "stormy"]).unwrap_err().to_string(),
        "`stormy` is not a benchmark: unary, storm, http, watch, retry, claim, claim-cost, members-share, revision-sweep, branches, waiters, herd, connections, decomposition, streams, stream-window, slow-backend"
    );
}

#[test]
fn an_only_that_names_a_benchmark_is_kept() {
    assert_eq!(parse(&["--only", "storm"]).unwrap().only, ["storm"]);
}

#[test]
fn the_shards_of_a_run_default_to_one_of_the_size_of_the_baseline() {
    let options = parse(&[]).unwrap();

    assert_eq!((options.shards, options.shard_vcpus), (1, None));
}

#[test]
fn the_shards_and_their_size_come_from_the_flags_on_redis() {
    let options = parse(&["--backend", "redis", "--shards", "4", "--shard-vcpus", "1"]).unwrap();

    assert_eq!((options.shards, options.shard_vcpus), (4, Some(1)));
}

#[test]
fn a_shard_count_of_zero_is_refused_with_its_message() {
    let error = parse(&["--shards", "0"]).unwrap_err();

    assert_eq!(error, ArgsError::NoShards);
    assert_eq!(
        error.to_string(),
        "`--shards` is zero: a Backend needs at least one shard"
    );
}

#[test]
fn more_shards_than_slots_are_refused_with_the_slot_count() {
    let error = parse(&["--backend", "redis", "--shards", "1025"]).unwrap_err();

    assert_eq!(error, ArgsError::MoreShardsThanSlots { found: 1025 });
    assert_eq!(
        error.to_string(),
        "`--shards` is 1025, more than the 1024 slots there are to share"
    );
}

#[test]
fn exactly_as_many_shards_as_slots_are_taken() {
    assert_eq!(
        parse(&["--backend", "redis", "--shards", "1024"])
            .unwrap()
            .shards,
        1024
    );
}

#[test]
fn a_shard_count_that_is_not_a_number_or_overflows_is_refused() {
    assert_eq!(
        parse(&["--shards", "some"]),
        Err(ArgsError::NotANumber {
            flag: "--shards",
            value: "some".to_owned()
        })
    );
    assert_eq!(
        parse(&["--shards", "70000"]),
        Err(ArgsError::NotANumber {
            flag: "--shards",
            value: "70000".to_owned()
        })
    );
}

#[test]
fn a_shard_size_of_zero_vcpus_is_refused_with_its_message() {
    let error = parse(&["--shard-vcpus", "0"]).unwrap_err();

    assert_eq!(error, ArgsError::NoShardVcpus);
    assert_eq!(
        error.to_string(),
        "`--shard-vcpus` is zero: a shard needs at least one vCPU"
    );
}

#[test]
fn a_shard_flag_beside_a_run_that_is_not_on_redis_alone_is_refused() {
    for backend in ["memory", "postgres", "both", "all"] {
        assert_eq!(
            parse(&["--backend", backend, "--shards", "2"]),
            Err(ArgsError::ShardFlagBesideNoRedis { flag: "--shards" }),
            "{backend}"
        );
        assert_eq!(
            parse(&["--backend", backend, "--shard-vcpus", "1"]),
            Err(ArgsError::ShardFlagBesideNoRedis {
                flag: "--shard-vcpus"
            }),
            "{backend}"
        );
    }
    assert_eq!(
        ArgsError::ShardFlagBesideNoRedis { flag: "--shards" }.to_string(),
        "`--shards` belongs to a run on Redis alone: give `--backend redis`"
    );
}

#[test]
fn one_shard_is_taken_on_any_backend() {
    assert_eq!(
        parse(&["--backend", "postgres", "--shards", "1"])
            .unwrap()
            .shards,
        1
    );
}

#[test]
fn a_group_limit_is_one_the_node_gives_every_op() {
    assert_eq!(parse(&[]).unwrap().group_limit, None);
    assert_eq!(
        parse(&["--only", "unary", "--group-limit", "100000"])
            .unwrap()
            .group_limit,
        Some(100_000)
    );
}

#[test]
fn a_group_limit_that_is_not_a_number_is_refused() {
    assert_eq!(
        parse(&["--group-limit", "many"]),
        Err(ArgsError::NotANumber {
            flag: "--group-limit",
            value: "many".to_owned()
        })
    );
}

#[test]
fn a_group_limit_of_zero_is_refused_with_its_message() {
    let error = parse(&["--group-limit", "0"]).unwrap_err();

    assert_eq!(error, ArgsError::NoGroupLimit);
    assert_eq!(
        error.to_string(),
        "`--group-limit` is zero: no attempt of the op could run in a group"
    );
}

#[test]
fn a_group_limit_beside_a_benchmark_that_calls_the_backend_in_process_is_refused() {
    for benchmark in ["claim", "claim-cost", "herd", "waiters"] {
        let error = parse(&["--only", benchmark, "--group-limit", "5"]).unwrap_err();

        assert_eq!(
            error,
            ArgsError::GroupLimitInProcess {
                benchmark: benchmark.to_owned()
            }
        );
        assert_eq!(
            error.to_string(),
            format!(
                "`--group-limit` is not honoured by `{benchmark}`: it calls the Backend in process, against no node to give the limit to"
            )
        );
    }
}

#[test]
fn a_group_limit_with_no_benchmark_named_is_refused_where_the_run_includes_one_that_calls_the_backend_in_process()
 {
    assert!(matches!(
        parse(&["--group-limit", "5"]),
        Err(ArgsError::GroupLimitInProcess { .. })
    ));
}

#[test]
fn a_group_limit_beside_benchmarks_that_run_on_a_node_is_taken() {
    assert_eq!(
        parse(&["--only", "unary", "--only", "storm", "--group-limit", "5"])
            .unwrap()
            .group_limit,
        Some(5)
    );
}

fn parse_with_pool(asked: Option<&'static str>) -> Result<Options, ArgsError> {
    Options::parse_with_env(
        Vec::<String>::new(),
        Path::new("/target/release"),
        &|name| (name == "OSTREL_BENCH_REDIS_POOL_SIZE").then(|| asked.map(str::to_owned))?,
    )
}

#[test]
fn the_pool_size_of_the_nodes_comes_from_the_environment_and_is_unset_without_it() {
    assert_eq!(parse_with_pool(None).unwrap().redis_pool_size, None);
    assert_eq!(parse_with_pool(Some("4")).unwrap().redis_pool_size, Some(4));
    assert_eq!(
        parse_with_pool(Some("0")).unwrap_err(),
        ArgsError::PoolSize(
            "OSTREL_BENCH_REDIS_POOL_SIZE is `0`: a pool needs at least one connection".to_owned()
        )
    );
}
