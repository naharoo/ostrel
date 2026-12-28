use super::*;

fn every_part() -> Vec<&'static str> {
    let mut every = PARTS.to_vec();
    every.push(DATABASE_TIME);
    #[cfg(feature = "test-clock")]
    every.push(INJECTED_TIME);
    #[cfg(feature = "test-clock")]
    every.push(TEST_SUPPORT);
    every
}

fn schema(name: &str) -> SchemaName {
    SchemaName::new(name).unwrap()
}

#[test]
fn every_part_names_its_objects_in_the_schema_and_leaves_no_placeholder() {
    for part in parts(&schema("tenant_a"), &TimeSource::Database) {
        assert!(!part.contains("{schema}"), "{part}");
        assert!(part.contains("\"tenant_a\"."), "{part}");
    }
}

/// A part without the bodies of its functions, which hold statements of their own.
fn outside_function_bodies(part: &str) -> String {
    part.split("$$")
        .enumerate()
        .filter(|(index, _)| index % 2 == 0)
        .flat_map(|(_, outside)| outside.lines())
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether running `statement` (lower case, outside a function body) again changes nothing.
fn is_idempotent(statement: &str) -> bool {
    statement.starts_with("create table if not exists")
        || statement.starts_with("create sequence if not exists")
        || statement.starts_with("create index if not exists")
        || statement.starts_with("create or replace function")
        || statement.starts_with("create unique index if not exists")
        || drops_the_old_admit_function(statement)
        || only_adds_missing_columns(statement)
        || statement == "do"
        || (statement.starts_with("insert into") && statement.ends_with("do nothing"))
}

fn drops_the_old_admit_function(statement: &str) -> bool {
    statement
        .strip_prefix("drop function if exists ")
        .is_some_and(|rest| rest.contains(".admit("))
}

fn only_adds_missing_columns(statement: &str) -> bool {
    let Some(rest) = statement.strip_prefix("alter table ") else {
        return false;
    };
    let Some((_table, clauses)) = rest.split_once(" add column if not exists ") else {
        return false;
    };
    clauses
        .split(',')
        .skip(1)
        .all(|clause| clause.trim_start().starts_with("add column if not exists "))
}

#[test]
fn an_alter_table_is_idempotent_only_when_it_consists_of_added_missing_columns() {
    assert!(is_idempotent(
        "alter table s.t add column if not exists a bigint not null default 0"
    ));
    assert!(is_idempotent(
        "alter table s.t add column if not exists a bigint, add column if not exists b text"
    ));
    assert!(!is_idempotent(
        "alter table s.t add column if not exists a bigint, drop column b"
    ));
    assert!(!is_idempotent(
        "alter table s.t add column if not exists a bigint, alter column c set not null"
    ));
    assert!(!is_idempotent("alter table s.t drop column if not exists b"));
    assert!(!is_idempotent("alter table s.t alter column c type text"));
}

#[test]
fn a_dropped_function_is_the_admit_function_and_no_other() {
    assert!(is_idempotent(
        "drop function if exists s.admit(text,bigint)"
    ));
    assert!(!is_idempotent("drop function if exists s.complete(text)"));
    assert!(!is_idempotent("drop function if exists s.admitted(text)"));
    assert!(!is_idempotent("drop function s.admit(text)"));
}

#[test]
fn every_part_is_idempotent_and_never_relies_on_the_search_path() {
    for part in every_part() {
        let sql = part.to_lowercase();
        assert!(!sql.contains("search_path"), "{part}");
        for statement in outside_function_bodies(&sql)
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            assert!(
                is_idempotent(statement),
                "not idempotent: {statement}"
            );
        }
    }
}

#[test]
fn every_part_leaves_no_placeholder_of_the_range_behind() {
    for part in parts(&schema("tenant_a"), &TimeSource::Database) {
        assert!(!part.contains("{max_time_micros}"), "{part}");
    }
}

#[test]
fn the_time_function_is_made_by_the_time_part_alone() {
    let defining = PARTS
        .iter()
        .filter(|part| part.contains("FUNCTION {schema}.backend_now"))
        .count();

    assert_eq!(defining, 0);
    assert!(DATABASE_TIME.contains("FUNCTION {schema}.backend_now"));
}

#[test]
fn no_part_every_deployment_gets_defines_a_function_only_tests_call() {
    let mut every = PARTS.to_vec();
    every.push(DATABASE_TIME);
    #[cfg(feature = "test-clock")]
    every.push(INJECTED_TIME);
    for part in every {
        assert!(!part.contains("FUNCTION {schema}.lose_call"), "{part}");
    }
}

#[test]
fn the_lock_is_one_per_deployment_and_ends_with_its_transaction() {
    let one = lock_statement(&schema("one"));
    let two = lock_statement(&schema("two"));

    assert_ne!(one, two);
    assert!(one.contains("pg_advisory_xact_lock"), "{one}");
    assert!(!one.contains("pg_advisory_lock("), "{one}");
}

#[test]
fn the_schema_is_made_only_when_it_is_missing() {
    let sql = ensure_schema(&schema("tenant_a"));

    assert!(sql.contains("IF NOT EXISTS (SELECT FROM pg_namespace WHERE nspname = 'tenant_a')"));
    assert!(!sql.contains("CREATE SCHEMA IF NOT EXISTS"), "{sql}");
}

#[test]
fn the_layout_is_read_and_recorded_in_the_schemas_meta_table() {
    let schema = schema("tenant_a");

    assert_eq!(
        read_layout(&schema),
        "SELECT value FROM \"tenant_a\".meta WHERE key = 'layout'"
    );
    assert_eq!(
        record_layout(&schema, 2),
        "INSERT INTO \"tenant_a\".meta (key, value) VALUES ('layout', '2') ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value"
    );
}
