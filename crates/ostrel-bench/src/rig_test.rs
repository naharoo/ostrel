use std::path::Path;
use std::time::Duration;

use ostrel_bench::args::Options;

use ostrel_bench::postgres::{PostgresRig, Route};

use super::{Backend, Settings, cluster_options_of, poll_note};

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
