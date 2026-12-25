use std::path::Path;

use ostrel_e2e::postgres::Durability;

use crate::args::{ArgsError, Backends, Options};
use crate::postgres::{PostgresRig, Route};

fn parse(args: &[&str]) -> Result<Options, ArgsError> {
    Options::parse(
        args.iter().map(|arg| (*arg).to_owned()),
        Path::new("/target/release"),
    )
}

#[test]
fn postgres_is_a_backend_and_runs_durable_and_direct_unless_told_otherwise() {
    assert_eq!(
        parse(&["--backend", "postgres"]).unwrap().backends,
        Backends::Postgres(PostgresRig::default())
    );
}

#[test]
fn the_route_and_the_synchronous_commit_of_the_postgres_rows_are_flags() {
    let options = parse(&[
        "--backend",
        "postgres",
        "--postgres-route",
        "pgbouncer",
        "--postgres-synchronous-commit",
        "off",
    ])
    .unwrap();

    assert_eq!(
        options.backends,
        Backends::Postgres(PostgresRig {
            route: Route::PgBouncer,
            durability: Durability::Asynchronous,
        })
    );
}

#[test]
fn the_flags_of_the_postgres_rows_may_come_before_the_backend() {
    let options = parse(&["--postgres-route", "pgbouncer", "--backend", "postgres"]).unwrap();

    assert_eq!(
        options.backends,
        Backends::Postgres(PostgresRig {
            route: Route::PgBouncer,
            durability: Durability::Durable,
        })
    );
}

#[test]
fn the_other_backends_are_unchanged() {
    assert_eq!(
        parse(&["--backend", "redis"]).unwrap().backends,
        Backends::Redis
    );
    assert_eq!(
        parse(&["--backend", "memory"]).unwrap().backends,
        Backends::Memory
    );
    assert_eq!(
        parse(&["--backend", "both"]).unwrap().backends,
        Backends::Both
    );
    assert_eq!(parse(&[]).unwrap().backends, Backends::Both);
}

#[test]
fn all_is_memory_redis_and_postgres_and_takes_the_flags_of_the_postgres_rows() {
    assert_eq!(
        parse(&["--backend", "all"]).unwrap().backends,
        Backends::All(PostgresRig::default())
    );
    let options = parse(&[
        "--backend",
        "all",
        "--postgres-route",
        "pgbouncer",
        "--postgres-synchronous-commit",
        "off",
    ])
    .unwrap();

    assert_eq!(
        options.backends,
        Backends::All(PostgresRig {
            route: Route::PgBouncer,
            durability: Durability::Asynchronous,
        })
    );
}

#[test]
fn decomposition_named_beside_all_is_not_refused_since_it_runs_on_the_other_backends() {
    let options = parse(&["--backend", "all", "--only", "decomposition"]).unwrap();

    assert_eq!(options.only, ["decomposition"]);
}

#[test]
fn a_backend_that_is_none_of_the_five_is_refused_naming_the_five() {
    let refused = parse(&["--backend", "etcd"]).unwrap_err();

    assert_eq!(refused, ArgsError::UnknownBackend("etcd".to_owned()));
    assert_eq!(
        refused.to_string(),
        "`etcd` is not a Backend the harness runs on: redis, memory, postgres, both or all"
    );
}

#[test]
fn an_unknown_route_is_refused_by_name() {
    let refused = parse(&["--backend", "postgres", "--postgres-route", "haproxy"]).unwrap_err();

    assert_eq!(
        refused.to_string(),
        "`haproxy` is not a route to Postgres the harness runs on: direct or pgbouncer"
    );
}

#[test]
fn an_unknown_synchronous_commit_is_refused_by_name() {
    let refused = parse(&[
        "--backend",
        "postgres",
        "--postgres-synchronous-commit",
        "local",
    ])
    .unwrap_err();

    assert_eq!(
        refused.to_string(),
        "`local` is not a synchronous commit setting the harness runs on: on or off"
    );
}

#[test]
fn a_flag_of_the_postgres_rows_without_postgres_is_refused() {
    for backend in [
        &["--backend", "redis"][..],
        &["--backend", "both"][..],
        &[][..],
    ] {
        let mut args = backend.to_vec();
        args.extend(["--postgres-route", "pgbouncer"]);
        let refused = parse(&args).unwrap_err();

        assert_eq!(
            refused.to_string(),
            "`--postgres-route` belongs to a run on Postgres: give `--backend postgres` or `--backend all`"
        );
    }
    let refused = parse(&[
        "--backend",
        "memory",
        "--postgres-synchronous-commit",
        "off",
    ])
    .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "`--postgres-synchronous-commit` belongs to a run on Postgres: give `--backend postgres` or `--backend all`"
    );
}

#[test]
fn decomposition_is_refused_on_postgres_when_asked_for_by_name() {
    let refused = parse(&["--backend", "postgres", "--only", "decomposition"]).unwrap_err();

    assert_eq!(refused, ArgsError::DecompositionOnPostgres);
    assert_eq!(
        refused.to_string(),
        "`decomposition` is not run on Postgres: it counts what Redis ran and used, and what it would read from Postgres is not designed"
    );
}

#[test]
fn a_latency_on_the_link_to_postgres_is_taken() {
    let options = parse(&["--backend", "postgres", "--backend-latency-ms", "5"]).unwrap();

    assert_eq!(options.backend_latency_ms, Some(5));
    assert_eq!(options.backends, Backends::Postgres(PostgresRig::default()));
}

#[test]
fn the_slow_backend_benchmark_is_taken_on_postgres_when_asked_for_by_name() {
    let options = parse(&["--backend", "postgres", "--only", "slow-backend"]).unwrap();

    assert_eq!(options.only, ["slow-backend"]);
}
