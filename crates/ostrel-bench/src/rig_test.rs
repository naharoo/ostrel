use std::path::Path;
use std::time::Duration;

use ostrel_bench::args::Options;

use ostrel_bench::postgres::{PostgresRig, Route};

use super::{
    Backend, LocalRig, REDIS_LIMITS, Settings, cluster_options_of, engine_line_of, in_process_note,
    poll_note, shard_limits, start_in_process_redis,
};

fn options(args: &[&str]) -> Options {
    Options::parse(
        args.iter().map(|arg| (*arg).to_owned()),
        Path::new("/target/release"),
    )
    .unwrap()
}

fn backend_of(name: &str) -> Backend {
    match name {
        "redis" => Backend::Redis,
        _postgres => Backend::Postgres(PostgresRig::default()),
    }
}

const BOUNCED: Backend = Backend::Postgres(PostgresRig {
    route: Route::PgBouncer,
    durability: ostrel_bench::postgres::Durability::Durable,
});

#[test]
fn a_latency_asked_for_is_put_on_the_link_of_every_cluster_whichever_the_backend() {
    for backend in ["redis", "postgres"] {
        let cluster = cluster_options_of(
            &options(&["--backend", backend, "--backend-latency-ms", "7"]),
            backend_of(backend),
            &Settings::default(),
        );

        assert_eq!(
            cluster.extra.backend_latency,
            Some(Duration::from_millis(7)),
            "{backend}"
        );
    }
}

#[test]
fn no_latency_asked_for_leaves_the_link_alone() {
    let cluster = cluster_options_of(
        &options(&["--backend", "postgres"]),
        backend_of("postgres"),
        &Settings::default(),
    );

    assert_eq!(cluster.extra.backend_latency, None);
}

fn poll_of(options: &Options, backend: Backend) -> Duration {
    cluster_options_of(options, backend, &Settings::default())
        .timing
        .poll_interval
}

#[test]
fn nodes_behind_a_pooler_poll_every_second_unless_told_otherwise_and_the_flag_wins() {
    let unset = options(&["--backend", "postgres", "--postgres-route", "pgbouncer"]);
    assert_eq!(poll_of(&unset, BOUNCED), Duration::from_secs(1));

    let told = options(&[
        "--backend",
        "postgres",
        "--postgres-route",
        "pgbouncer",
        "--poll-ms",
        "100",
    ]);
    assert_eq!(poll_of(&told, BOUNCED), Duration::from_millis(100));
}

#[test]
fn nodes_that_are_not_behind_a_pooler_keep_the_poll_of_the_harness() {
    let harness = poll_of(&options(&["--backend", "redis"]), Backend::Redis);
    let all = options(&["--backend", "all", "--postgres-route", "pgbouncer"]);

    assert_eq!(poll_of(&all, Backend::Redis), harness);
    assert_eq!(
        poll_of(&all, Backend::Postgres(PostgresRig::default())),
        harness
    );
}

#[test]
fn the_rows_behind_a_pooler_say_how_often_their_nodes_poll_and_no_other_row_says_it() {
    let unset = options(&["--backend", "postgres", "--postgres-route", "pgbouncer"]);
    assert_eq!(
        poll_note(BOUNCED, &unset).as_deref(),
        Some(
            "[postgres-pgbouncer] nodes poll the Backend every 1000 ms (the default of a row behind a pooler)"
        )
    );
    let told = options(&[
        "--backend",
        "postgres",
        "--postgres-route",
        "pgbouncer",
        "--poll-ms",
        "100",
    ]);
    assert_eq!(
        poll_note(BOUNCED, &told).as_deref(),
        Some("[postgres-pgbouncer] nodes poll the Backend every 100 ms (--poll-ms)")
    );
    assert_eq!(poll_note(Backend::Redis, &told), None);
    assert_eq!(
        poll_note(Backend::Postgres(PostgresRig::default()), &told),
        None
    );
}

const ASYNCHRONOUS: ostrel_bench::postgres::Durability =
    ostrel_bench::postgres::Durability::Asynchronous;

fn postgres(route: Route, durability: ostrel_bench::postgres::Durability) -> Backend {
    Backend::Postgres(PostgresRig { route, durability })
}

#[test]
fn the_four_rows_of_postgres_and_the_other_two_are_labelled_each_by_its_own_name() {
    let durable = ostrel_bench::postgres::Durability::Durable;

    assert_eq!(Backend::Redis.name(), "redis");
    assert_eq!(Backend::Memory.name(), "memory");
    assert_eq!(postgres(Route::Direct, durable).name(), "postgres");
    assert_eq!(
        postgres(Route::Direct, ASYNCHRONOUS).name(),
        "postgres-async"
    );
    assert_eq!(
        postgres(Route::PgBouncer, durable).name(),
        "postgres-pgbouncer"
    );
    assert_eq!(
        postgres(Route::PgBouncer, ASYNCHRONOUS).name(),
        "postgres-pgbouncer-async"
    );
}

#[test]
fn a_benchmark_that_runs_in_process_is_labelled_by_the_direct_connection_it_measured() {
    for name in ["claim", "revision-sweep", "branches", "waiters", "herd"] {
        assert_eq!(BOUNCED.measured_by(name).name(), "postgres", "{name}");
        assert_eq!(
            postgres(Route::PgBouncer, ASYNCHRONOUS)
                .measured_by(name)
                .name(),
            "postgres-async",
            "{name}"
        );
    }
}

#[test]
fn a_benchmark_a_node_serves_keeps_the_label_of_the_route_it_went_through() {
    for name in ["unary", "watch", "slow-backend", "connections"] {
        assert_eq!(BOUNCED.measured_by(name), BOUNCED, "{name}");
    }
}

#[test]
fn no_other_row_changes_its_label_in_process() {
    for backend in [
        Backend::Redis,
        Backend::Memory,
        Backend::Postgres(PostgresRig::default()),
    ] {
        assert_eq!(backend.measured_by("claim"), backend);
    }
}

#[test]
fn a_row_behind_a_pooler_says_its_in_process_benchmarks_bypass_it_and_no_other_row_says_so() {
    assert_eq!(
        in_process_note(BOUNCED).as_deref(),
        Some(
            "[postgres-pgbouncer] the in-process benchmarks (claim, claim-cost, members-share, revision-sweep, branches, waiters, herd) call the Backend port straight at the server and bypass the pooler: their rows are labelled [postgres]"
        )
    );
    assert_eq!(
        in_process_note(postgres(Route::PgBouncer, ASYNCHRONOUS)).as_deref(),
        Some(
            "[postgres-pgbouncer-async] the in-process benchmarks (claim, claim-cost, members-share, revision-sweep, branches, waiters, herd) call the Backend port straight at the server and bypass the pooler: their rows are labelled [postgres-async]"
        )
    );
    assert_eq!(in_process_note(Backend::Redis), None);
    assert_eq!(
        in_process_note(Backend::Postgres(PostgresRig::default())),
        None
    );
}

#[test]
fn a_cluster_on_redis_runs_on_the_bench_engine() {
    let cluster = cluster_options_of(
        &options(&["--backend", "redis"]),
        Backend::Redis,
        &Settings::default(),
    );

    assert_eq!(cluster.server, ostrel_e2e::redis::Server::Valkey8);
}

#[test]
fn a_cluster_on_postgres_keeps_the_default_server_which_a_postgres_node_may_not_set() {
    let cluster = cluster_options_of(
        &options(&["--backend", "postgres"]),
        backend_of("postgres"),
        &Settings::default(),
    );

    assert_eq!(cluster.server, ostrel_e2e::redis::Server::default());
}

#[tokio::test]
async fn the_in_process_benchmarks_run_on_the_bench_engine() {
    let redis = start_in_process_redis().await.expect("a Valkey starts");

    assert_eq!(redis.server(), ostrel_e2e::redis::Server::Valkey8);
}

#[tokio::test]
async fn the_header_names_the_image_of_the_server_the_rig_started() {
    let redis = ostrel_e2e::redis::Redis::start_of(ostrel_e2e::redis::Server::Valkey)
        .await
        .expect("a Valkey starts");

    let line = engine_line_of(&redis).await.expect("the engine is told");

    assert!(
        line.starts_with("backend engine: valkey/valkey:7.2-alpine, valkey_version 7.2."),
        "{line}"
    );
}

#[test]
fn a_shard_is_the_size_of_the_baseline_redis_unless_the_run_says_its_vcpus() {
    assert_eq!(shard_limits(None), REDIS_LIMITS);
    let constrained = shard_limits(Some(1));
    assert_eq!(constrained.cpus, 1);
    assert_eq!(constrained.memory_bytes, REDIS_LIMITS.memory_bytes);
}

#[test]
fn a_group_limit_asked_for_is_the_limit_of_every_op_of_the_cluster() {
    let limited = cluster_options_of(
        &options(&[
            "--backend",
            "postgres",
            "--only",
            "unary",
            "--group-limit",
            "100000",
        ]),
        backend_of("postgres"),
        &Settings::default(),
    );
    let unlimited = cluster_options_of(
        &options(&["--backend", "postgres"]),
        backend_of("postgres"),
        &Settings::default(),
    );

    assert_eq!(limited.extra.options.group_max_in_flight, Some(100_000));
    assert_eq!(unlimited.extra.options.group_max_in_flight, None);
}

#[tokio::test]
async fn a_group_limit_is_refused_by_a_node_on_the_memory_backend() {
    let started = LocalRig::start(
        Backend::Memory,
        &options(&[
            "--backend",
            "memory",
            "--only",
            "unary",
            "--group-limit",
            "5",
        ]),
        Settings::default(),
        &[],
    )
    .await;

    assert_eq!(
        started.err().map(|error| error.to_string()),
        Some("a node on the memory Backend takes no group limit of its own".to_owned())
    );
}
