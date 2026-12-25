use std::path::Path;

use ostrel_e2e::postgres::Durability;

use crate::args::{ArgsError, Backends, Options};
use crate::postgres::{PostgresRig, Route};
use crate::remote::{RemoteRefusal, Secret};

fn env(name: &str) -> Option<String> {
    match name {
        "BENCH_SECRET" => Some("client-secret-value".to_owned()),
        "ADMIN_SECRET" => Some("admin-secret-value".to_owned()),
        "POSTGRES_URL" => Some("postgres://runner:pw@db.invalid:5432/bench".to_owned()),
        "POSTGRESQL_URL" => Some("postgresql://runner:pw@db.invalid:5432/bench".to_owned()),
        "REDIS_URL" => Some("rediss://runner:pw@backend.invalid:6379".to_owned()),
        _unset => None,
    }
}

const BASE: [&str; 20] = [
    "remote",
    "--node",
    "http://n1.invalid:7700,http://n1.invalid:7710,http://n1.invalid:9090",
    "--client-id",
    "bench",
    "--client-secret-env",
    "BENCH_SECRET",
    "--admin-id",
    "bench-admin",
    "--admin-secret-env",
    "ADMIN_SECRET",
    "--reset-command",
    "./reset.sh",
    "--expected-nodes",
    "1",
    "--data-listener",
    "internal",
    "--only",
    "unary",
    "--only",
];

fn remote(extra: &[&str]) -> Result<Options, ArgsError> {
    let mut args = BASE.to_vec();
    args.push("claim");
    args.extend(extra);
    Options::parse_with_env(
        args.iter().map(|arg| (*arg).to_owned()),
        Path::new("/target/release"),
        &env,
    )
}

fn refusal(result: Result<Options, ArgsError>) -> RemoteRefusal {
    match result {
        Err(ArgsError::Remote(refusal)) => refusal,
        other => panic!("expected a refusal of the remote rig, got {other:?}"),
    }
}

#[test]
fn the_remote_rig_accepts_a_postgres_url_and_a_schema_prefix() {
    let options = remote(&[
        "--backend",
        "postgres",
        "--backend-url-env",
        "POSTGRES_URL",
        "--schema-prefix",
        "bench_",
    ])
    .unwrap();

    assert_eq!(
        options.backends,
        Backends::Postgres(PostgresRig::default())
    );
    let input = options.remote.unwrap();
    assert_eq!(
        input.backend_url,
        Secret::new("postgres://runner:pw@db.invalid:5432/bench")
    );
    assert_eq!(input.key_prefix, "bench_");
}

#[test]
fn the_remote_rig_accepts_the_postgresql_scheme_too() {
    let options = remote(&[
        "--backend",
        "postgres",
        "--backend-url-env",
        "POSTGRESQL_URL",
        "--schema-prefix",
        "bench_",
    ]);

    assert!(options.is_ok(), "{options:?}");
}

#[test]
fn the_remote_rig_without_a_backend_flag_still_measures_redis() {
    let options = remote(&[
        "--backend-url-env",
        "REDIS_URL",
        "--key-prefix",
        "bench:",
    ])
    .unwrap();

    assert_eq!(options.backends, Backends::Redis);
}

#[test]
fn a_remote_run_on_postgres_needs_a_schema_prefix() {
    let refused = refusal(remote(&[
        "--backend",
        "postgres",
        "--backend-url-env",
        "POSTGRES_URL",
    ]));

    assert_eq!(refused, RemoteRefusal::NoSchemaPrefix);
    assert_eq!(
        refused.to_string(),
        "the remote rig has no schema prefix: give `--schema-prefix`"
    );
}

#[test]
fn a_key_prefix_is_a_redis_keyspace_and_is_refused_on_postgres() {
    let refused = refusal(remote(&[
        "--backend",
        "postgres",
        "--backend-url-env",
        "POSTGRES_URL",
        "--schema-prefix",
        "bench_",
        "--key-prefix",
        "bench:",
    ]));

    assert_eq!(refused, RemoteRefusal::KeyPrefixOnPostgres);
    assert_eq!(
        refused.to_string(),
        "`--key-prefix` is a Redis keyspace: a remote run on Postgres takes `--schema-prefix`"
    );
}

#[test]
fn a_schema_prefix_is_refused_on_redis() {
    let refused = refusal(remote(&[
        "--backend-url-env",
        "REDIS_URL",
        "--key-prefix",
        "bench:",
        "--schema-prefix",
        "bench_",
    ]));

    assert_eq!(refused, RemoteRefusal::SchemaPrefixOnRedis);
    assert_eq!(
        refused.to_string(),
        "`--schema-prefix` is a Postgres schema: a remote run on Redis takes `--key-prefix`"
    );
}

#[test]
fn a_schema_prefix_that_is_no_identifier_is_refused() {
    let refused = refusal(remote(&[
        "--backend",
        "postgres",
        "--backend-url-env",
        "POSTGRES_URL",
        "--schema-prefix",
        "Bench-",
    ]));

    assert_eq!(
        refused,
        RemoteRefusal::SchemaPrefixNotAnIdentifier("Bench-".to_owned())
    );
    assert_eq!(
        refused.to_string(),
        "`--schema-prefix` is `Bench-`, which is not the start of a schema name: it holds only lowercase letters, digits and underscores, begins with a lowercase letter or an underscore, and does not begin with pg_"
    );
}

#[test]
fn a_schema_prefix_that_leaves_no_room_for_a_benchmarks_schema_is_refused() {
    let long = "p".repeat(37);
    let refused = refusal(remote(&[
        "--backend",
        "postgres",
        "--backend-url-env",
        "POSTGRES_URL",
        "--schema-prefix",
        &long,
    ]));

    assert_eq!(
        refused.to_string(),
        format!(
            "`--schema-prefix` is `{long}`, which is longer than 36 bytes: the benchmark's name and an id follow it in a schema name of 63 bytes at most"
        )
    );
}

#[test]
fn a_schema_prefix_that_does_not_end_in_an_underscore_is_refused() {
    let refused = refusal(remote(&[
        "--backend",
        "postgres",
        "--backend-url-env",
        "POSTGRES_URL",
        "--schema-prefix",
        "bench",
    ]));

    assert_eq!(
        refused,
        RemoteRefusal::SchemaPrefixNotDelimited("bench".to_owned())
    );
    assert_eq!(
        refused.to_string(),
        "`--schema-prefix` is `bench`, which does not end in `_`: the benchmark's name follows it at once, and a grant over `bench*` would also cover every other schema that begins with it"
    );
}

#[test]
fn a_backend_url_that_is_not_postgres_is_refused_on_postgres_without_showing_it() {
    let refused = refusal(remote(&[
        "--backend",
        "postgres",
        "--backend-url-env",
        "REDIS_URL",
        "--schema-prefix",
        "bench_",
    ]));

    assert_eq!(refused, RemoteRefusal::BackendUrlNotPostgres);
    assert_eq!(
        refused.to_string(),
        "the Backend url of `--backend-url-env` is not a Postgres url: it begins `postgres://` or `postgresql://`"
    );
}

#[test]
fn a_postgres_url_is_refused_on_redis_without_showing_it() {
    let refused = refusal(remote(&[
        "--backend-url-env",
        "POSTGRES_URL",
        "--key-prefix",
        "bench:",
    ]));

    assert_eq!(refused, RemoteRefusal::PostgresUrlOnRedis);
    assert_eq!(
        refused.to_string(),
        "the Backend url of `--backend-url-env` is a Postgres url: a remote run on Postgres takes `--backend postgres`"
    );
}

#[test]
fn the_flags_that_start_a_postgres_are_refused_remotely() {
    let route = refusal(remote(&[
        "--backend",
        "postgres",
        "--postgres-route",
        "pgbouncer",
    ]));
    assert_eq!(route, RemoteRefusal::PostgresRoute);
    assert_eq!(
        route.to_string(),
        "`--postgres-route` is not run remotely: the remote rig starts no Postgres and no pooler"
    );

    let commit = refusal(remote(&[
        "--backend",
        "postgres",
        "--postgres-synchronous-commit",
        "off",
    ]));
    assert_eq!(commit, RemoteRefusal::PostgresSynchronousCommit);
    assert_eq!(
        commit.to_string(),
        "`--postgres-synchronous-commit` is not run remotely: the remote rig starts no Postgres"
    );
}

#[test]
fn what_the_remote_rig_refused_before_it_still_refuses_on_postgres() {
    let decomposition = remote(&[
        "--backend",
        "postgres",
        "--only",
        "decomposition",
    ]);
    assert_eq!(refusal(decomposition), RemoteRefusal::Decomposition);

    for backend in ["memory", "both"] {
        assert_eq!(
            refusal(remote(&["--backend", backend])),
            RemoteRefusal::Backend(backend.to_owned())
        );
    }
}

#[test]
fn the_postgres_rig_of_a_remote_run_is_the_default_one() {
    let options = remote(&[
        "--backend",
        "postgres",
        "--backend-url-env",
        "POSTGRES_URL",
        "--schema-prefix",
        "bench_",
    ])
    .unwrap();

    assert_eq!(
        options.backends,
        Backends::Postgres(PostgresRig {
            route: Route::Direct,
            durability: Durability::Durable,
        })
    );
}
