use ostrel_bench::command_stats::CommandStats;
use ostrel_e2e::redis::Redis;

use super::{
    ADMISSIONS, CLAIMS_PER_COUNT, OP, claim_cost, commandstats_reader, members_share, one_group,
    refused_on, timed_claim,
};
use crate::costs::{backend_on, parsed, registration_of};
use crate::keyspace::Keyspace;
use ostrel_backend::types::SessionId;
use ostrel_gateway_proto::identifiers::{GroupName, OpId};

/// How many keys of the sets of running attempts the Backend holds, and how many members each holds.
async fn running_sets(url: &str) -> Vec<u64> {
    let client = redis::Client::open(url).expect("the url of the container is one");
    let mut connection = client
        .get_multiplexed_async_connection()
        .await
        .expect("the container answers");
    let keys: Vec<String> = redis::cmd("KEYS")
        .arg("*ginflight*")
        .query_async(&mut connection)
        .await
        .expect("the keys are listed");
    let mut sizes = Vec::new();
    for key in keys {
        let size: u64 = redis::cmd("ZCARD")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .expect("a set is counted");
        sizes.push(size);
    }
    sizes.sort_unstable();
    sizes
}

#[tokio::test]
async fn a_claim_cost_row_runs_with_exactly_the_attempts_it_names_and_each_measured_claim_ends() {
    let redis = Redis::start().await.expect("a Redis starts");

    let rows = claim_cost(Keyspace::local(redis.url()), &[6])
        .await
        .expect("the claim costs are measured");

    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "claim with 0 running attempts",
            "claim with 6 running attempts"
        ]
    );
    assert!(rows.iter().all(|row| row.n == CLAIMS_PER_COUNT));
    assert_eq!(
        running_sets(redis.url()).await,
        [6],
        "after the last row only the attempts it set up run: every measured claim was ended"
    );
}

#[tokio::test]
async fn claim_cost_on_postgres_is_refused_with_the_reason_and_measures_nothing() {
    let keys = Keyspace::postgres_under("postgres://nobody@nowhere.invalid/none", "bench_");

    let refusal = claim_cost(keys, &[5])
        .await
        .expect_err("postgres has no command counters");

    assert_eq!(
        refusal.to_string(),
        format!(
            "`claim-cost` is not measured on Postgres: {}",
            ostrel_bench::postgres::skipped("claim-cost").expect("a reason")
        )
    );
    assert_eq!(
        members_share(keys).await.expect_err("refused").to_string(),
        format!(
            "`members-share` is not measured on Postgres: {}",
            ostrel_bench::postgres::skipped("members-share").expect("a reason")
        )
    );
}

#[test]
fn only_postgres_refuses_a_benchmark() {
    let redis = Keyspace::local("redis://unused.invalid");
    let postgres = Keyspace::postgres_under("postgres://unused.invalid/none", "bench_");
    assert_eq!(refused_on(redis, "claim-cost"), None);
    assert!(refused_on(postgres, "claim-cost").is_some());
    assert_eq!(refused_on(postgres, "claim"), None);
}

#[tokio::test]
async fn a_claim_that_takes_no_invocation_fails_with_the_count_it_took() {
    let redis = Redis::start().await.expect("a Redis starts");
    let backend = backend_on(Keyspace::local(redis.url()), "claim-cost")
        .await
        .expect("a Backend connects");
    let op: OpId = parsed(OP).expect("an op");
    let group: GroupName = parsed("mine").expect("a group");
    let registration = registration_of(&group, &op, &SessionId::try_from("claimer").unwrap());
    backend
        .register(registration.clone())
        .await
        .expect("registers");

    let failed = timed_claim(backend.as_ref(), &registration, "empty").await;

    assert_eq!(
        failed.expect_err("nothing is queued").to_string(),
        "a claim took 0 invocations, not one"
    );
}

#[tokio::test]
async fn reading_the_counters_runs_one_info_and_nothing_else() {
    let redis = Redis::start().await.expect("a Redis starts");
    let read = commandstats_reader(Keyspace::local(redis.url()))
        .await
        .expect("a reader opens");
    let before = CommandStats::parse(&read().await.expect("a report")).expect("parses");

    let after = CommandStats::parse(&read().await.expect("a report")).expect("parses");

    let between = after.since(&before).expect("counters only grow");
    let ran: Vec<(&str, u64)> = between
        .iter()
        .filter(|(_name, stat)| stat.calls > 0)
        .map(|(name, stat)| (name, stat.calls))
        .collect();
    assert_eq!(ran, [("info", 1)]);
}

#[test]
fn an_op_that_lists_no_group_or_two_is_not_the_one_the_responders_form() {
    assert_eq!(one_group(1).map_err(|error| error.to_string()), Ok(()));
    for listed in [0, 2] {
        assert_eq!(
            one_group(listed).expect_err("not one group").to_string(),
            format!("the op lists {listed} groups, not the one the Responders form")
        );
    }
}

#[tokio::test]
async fn the_members_share_is_measured_with_one_row_over_the_admissions() {
    let redis = Redis::start().await.expect("a Redis starts");

    let rows = members_share(Keyspace::local(redis.url()))
        .await
        .expect("the share is measured");

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "members read, 60 Responders");
    assert_eq!(rows[0].n, ADMISSIONS);
}
