use ostrel_e2e::postgres::Durability;

use crate::postgres::{PostgresRig, Route, SERVER_CONFIG, SchemaError, schema_of, skipped};

#[test]
fn the_default_rig_is_the_durable_server_commands_reach_directly() {
    assert_eq!(
        PostgresRig::default(),
        PostgresRig {
            route: Route::Direct,
            durability: Durability::Durable,
        }
    );
}

#[test]
fn a_route_is_taken_by_its_name_and_any_other_is_refused_by_name() {
    assert_eq!(Route::parse("direct"), Ok(Route::Direct));
    assert_eq!(Route::parse("pgbouncer"), Ok(Route::PgBouncer));
    let refused = Route::parse("haproxy").unwrap_err();
    assert_eq!(
        refused.to_string(),
        "`haproxy` is not a route to Postgres the harness runs on: direct or pgbouncer"
    );
}

#[test]
fn a_synchronous_commit_setting_is_on_or_off_and_any_other_is_refused_by_name() {
    assert_eq!(
        crate::postgres::durability_of("on"),
        Ok(Durability::Durable)
    );
    assert_eq!(
        crate::postgres::durability_of("off"),
        Ok(Durability::Asynchronous)
    );
    let refused = crate::postgres::durability_of("local").unwrap_err();
    assert_eq!(
        refused.to_string(),
        "`local` is not a synchronous commit setting the harness runs on: on or off"
    );
}

#[test]
fn decomposition_is_not_run_on_postgres_and_says_why() {
    assert_eq!(
        skipped("decomposition"),
        Some(
            "it counts what Redis ran and used, and what it would read from Postgres is not designed"
        )
    );
}

#[test]
fn the_benchmarks_that_read_what_redis_scripts_ran_are_not_run_on_postgres_and_say_so() {
    for name in ["claim-cost", "members-share"] {
        assert_eq!(
            skipped(name),
            Some(
                "it counts the commands and the time of Redis scripts, which Postgres has none of"
            ),
            "{name}"
        );
    }
}

#[test]
fn every_other_benchmark_runs_on_postgres_the_slow_backend_one_through_the_relay_among_them() {
    for name in crate::selection::BENCHMARKS {
        if !matches!(name, "decomposition" | "claim-cost" | "members-share") {
            assert_eq!(skipped(name), None, "{name}");
        }
    }
    assert!(crate::selection::BENCHMARKS.contains(&"slow-backend"));
}

#[test]
fn a_benchmarks_schema_is_its_prefix_its_name_and_an_id() {
    assert_eq!(
        schema_of("bench_", "claim", "0a1b2c3d4e5f")
            .unwrap()
            .as_str(),
        "bench_claim_0a1b2c3d4e5f"
    );
    assert_eq!(
        schema_of("bench_", "revision-sweep", "0a1b2c3d4e5f")
            .unwrap()
            .as_str(),
        "bench_revision_sweep_0a1b2c3d4e5f"
    );
}

#[test]
fn a_prefix_that_is_not_an_identifier_gives_no_schema() {
    assert_eq!(
        schema_of("Bench-", "claim", "0a1b2c3d4e5f").unwrap_err(),
        SchemaError::NotAnIdentifier("Bench-".to_owned())
    );
}

#[test]
fn a_prefix_that_leaves_no_room_for_the_longest_name_and_the_id_gives_no_schema() {
    let long = "p".repeat(37);
    assert_eq!(
        schema_of(&long, "claim", "0a1b2c3d4e5f").unwrap_err(),
        SchemaError::TooLong {
            prefix: long.clone(),
            longest: 36,
        }
    );
    let fits = "p".repeat(36);
    assert!(schema_of(&fits, "revision-sweep", "0a1b2c3d4e5f").is_ok());
}

#[test]
fn the_server_config_is_the_one_the_record_publishes() {
    assert!(SERVER_CONFIG.contains("shared_buffers = 768MB"));
    assert!(SERVER_CONFIG.contains("shared_preload_libraries = 'pg_stat_statements'"));
}
