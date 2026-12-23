use super::*;

fn schema(name: &str) -> SchemaName {
    SchemaName::new(name).unwrap()
}

#[test]
fn every_part_names_its_objects_in_the_schema_and_leaves_no_placeholder() {
    for part in parts(&schema("tenant_a")) {
        assert!(!part.contains("{schema}"), "{part}");
        assert!(part.contains("\"tenant_a\"."), "{part}");
    }
}

#[test]
fn every_part_is_idempotent_and_never_relies_on_the_search_path() {
    for part in PARTS {
        let sql = part.to_lowercase();
        assert!(!sql.contains("search_path"), "{part}");
        for statement in sql.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            assert!(
                statement.starts_with("create table if not exists")
                    || statement.starts_with("create index if not exists")
                    || statement.starts_with("create or replace function")
                    || statement.starts_with("create unique index if not exists"),
                "not idempotent: {statement}"
            );
        }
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
