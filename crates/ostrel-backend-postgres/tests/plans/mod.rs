//! The plans of the two reads that must come out of an index in order: a claim reading one queue oldest first,
//! and the listing of calls in the byte order of their ids. The queries are taken from the SQL the adapter ships and
//! planned as the server plans them inside a function, on a plan that does not know its parameters.

use crate::contention::{OP, Rig, rig};
use ostrel_backend::{BoxError, Clock};
use std::time::Duration;
use tokio_postgres::SimpleQueryMessage;

const CLAIM_SQL: &str = include_str!("../../src/sql/claim.sql");
const EXPIRING_SQL: &str = include_str!("../../src/sql/expiring.sql");

/// The text between two markers of a shipped SQL file, with the schema filled in.
fn between(file: &str, from: &str, to: &str, schema: &str) -> Result<String, BoxError> {
    let (_, after) = file.split_once(from).ok_or("no start marker")?;
    let (between, _) = after.split_once(to).ok_or("no end marker")?;
    Ok(between.replace("{schema}", &format!("\"{schema}\"")))
}

async fn plan(rig: &Rig, prepare: &str, execute: &str) -> Result<String, BoxError> {
    let admin = rig.connection().await?;
    admin
        .client
        .batch_execute(&format!(
            "SELECT set_config('ostrel.test_now', '{}', false); \
             SET plan_cache_mode = force_generic_plan; {prepare}",
            rig.clock.now().unix_micros()
        ))
        .await?;
    let messages = admin
        .client
        .simple_query(&format!("EXPLAIN (COSTS OFF) {execute}"))
        .await?;
    Ok(messages
        .iter()
        .filter_map(|message| match message {
            SimpleQueryMessage::Row(row) => row.get(0).map(str::to_owned),
            SimpleQueryMessage::CommandComplete(_) | SimpleQueryMessage::RowDescription(_) | _ => {
                None
            }
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

async fn fill(rig: &Rig) -> Result<(), BoxError> {
    let admin = rig.connection().await?;
    admin
        .client
        .batch_execute(&format!(
            "INSERT INTO \"{s}\".invocations (op, grp, call_id, branch, attempt, enqueued_at, expires_at, avoid_session) \
             SELECT CASE WHEN n % 2 = 0 THEN '{OP}' ELSE 'other.v1.Other/Op' END, \
                    CASE WHEN n % 3 = 0 THEN '*' ELSE 'default' END, \
                    'c_' || n, '', 1, 1700000000000000 + n, 1800000000000000, '' \
             FROM generate_series(1, 30000) AS n; \
             INSERT INTO \"{s}\".calls (call_id, op, init, admitted_at, deadline, dispatch_grace, state, span_id, tenant, \
                 scope, client_id, exchange_pattern, timeout_ms, encrypt_payloads, result_retention, caller_node, \
                 broadcast, group_limit_groups, group_limit_values, sampled, trace_id) \
             SELECT 'c_' || n, '{OP}', ''::bytea, 1, 2, 3, 'ADMITTED', '', 't', 's', 'c', 1, 1, false, 1, 'n', false, \
                    '{{}}', '{{}}', false, '' FROM generate_series(1, 30000) AS n; \
             ANALYZE \"{s}\".invocations; ANALYZE \"{s}\".calls",
            s = rig.schema
        ))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_claim_reads_one_queue_in_order_from_the_index_and_from_its_position_without_a_sort()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    fill(&rig).await?;
    let query = between(
        CLAIM_SQL,
        "FOR v_row IN\n            ",
        "\n        LOOP",
        &rig.schema,
    )?
    .replace("v_min", "(-9223372036854775807 - 1)")
    .replace("p_op", "$1")
    .replace("p_queue", "$2")
    .replace("v_from_at", "$3")
    .replace("v_from_id", "$4");

    let planned = plan(
        &rig,
        &format!("PREPARE scan(text, text, bigint, bigint) AS {query}"),
        "EXECUTE scan('x', 'default', 1700000000010000, 1)",
    )
    .await?;

    assert!(
        planned.contains("Index Scan using invocations_queue")
            && planned
                .lines()
                .any(|line| line.contains("Index Cond") && line.contains("enqueued_at"))
            && !planned.contains("Sort")
            && !planned.contains("Seq Scan"),
        "{planned}"
    );
    Ok(())
}

#[tokio::test]
async fn the_listing_of_calls_reads_the_byte_order_of_their_ids_from_an_index_after_its_cursor_without_a_sort()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    fill(&rig).await?;

    let planned = plan(
        &rig,
        &format!(
            "PREPARE page(text, integer, text, text, text, bigint, text[]) AS \
             SELECT * FROM \"{}\".list_calls($1, $2, $3, $4, $5, $6, $7)",
            rig.schema
        ),
        "EXECUTE page('c_100', 51, NULL, NULL, NULL, NULL, NULL)",
    )
    .await?;

    assert!(
        planned.contains("Index Scan using calls_by_id_bytes")
            && planned
                .lines()
                .any(|line| line.contains("Index Cond") && line.contains("call_id"))
            && !planned.contains("Sort")
            && !planned.contains("Seq Scan"),
        "{planned}"
    );
    Ok(())
}

#[tokio::test]
async fn the_quota_sweep_reads_the_slots_oldest_first_from_an_index_without_a_sort()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let admin = rig.connection().await?;
    admin
        .client
        .batch_execute(&format!(
            "INSERT INTO \"{s}\".quota_slots (key, call_id, taken_at) \
             SELECT 'quota_' || (n % 50), 'c_' || n, 1700000000000000 + n \
             FROM generate_series(1, 30000) AS n; \
             ANALYZE \"{s}\".quota_slots",
            s = rig.schema
        ))
        .await?;
    let query = between(
        EXPIRING_SQL,
        "WITH stale AS (\n            ",
        "\n        ), deleted AS (\n            DELETE FROM {schema}.quota_slots",
        &rig.schema,
    )?
    .replace("v_now", "$1")
    .replace("p_batch - v_rates", "$2");

    let planned = plan(
        &rig,
        &format!("PREPARE stale(bigint, bigint) AS {query}"),
        "EXECUTE stale(1800000000000000, 100)",
    )
    .await?;

    assert!(
        planned.contains("Index Scan using quota_slots_by_taken")
            && !planned.contains("Sort")
            && !planned.contains("Seq Scan"),
        "{planned}"
    );
    Ok(())
}

#[tokio::test]
async fn the_probe_for_a_limited_call_reads_only_the_limited_calls_of_the_op_from_a_partial_index()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    fill(&rig).await?;
    let admin = rig.connection().await?;
    admin
        .client
        .batch_execute(&format!(
            "UPDATE \"{s}\".calls SET group_limit_default = 1 WHERE call_id = 'c_7'; ANALYZE \"{s}\".calls",
            s = rig.schema
        ))
        .await?;
    let query = between(
        CLAIM_SQL,
        "SELECT EXISTS (\n        ",
        "\n    ) INTO v_limited",
        &rig.schema,
    )?
    .replace("coalesce(v_probed, '{}')", "$1");

    let planned = plan(
        &rig,
        &format!("PREPARE probe(text[]) AS SELECT EXISTS ({query})"),
        "EXECUTE probe(ARRAY['x'])",
    )
    .await?;

    assert!(
        planned.contains("calls_limited_by_op") && !planned.contains("Seq Scan"),
        "{planned}"
    );
    Ok(())
}
