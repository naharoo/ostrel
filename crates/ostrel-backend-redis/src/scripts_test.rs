use std::num::NonZeroU32;

use super::*;
use crate::connection::CommandPool;
use crate::keys::KeyPrefix;
use crate::settings::RedisTarget;
use crate::test_support::TestRedis;
use crate::time::TimeSource;

fn prefix() -> KeyPrefix {
    KeyPrefix::new("test:").unwrap()
}

async fn open(redis: &TestRedis) -> CommandPool {
    CommandPool::open(
        RedisTarget::standalone(&redis.url).unwrap(),
        NonZeroU32::new(1).unwrap(),
        crate::test_support::COMMAND_TIMEOUT,
    )
    .await
    .unwrap()
}

async fn loaded(redis: &TestRedis, scripts: &Scripts) -> Vec<bool> {
    let mut command = redis::cmd("SCRIPT");
    command.arg("EXISTS");
    for name in ScriptName::ALL {
        command.arg(&scripts.script(name).sha);
    }
    command.query_async(&mut redis.admin().await).await.unwrap()
}

async fn flush_scripts(redis: &TestRedis) {
    redis::cmd("SCRIPT")
        .arg("FLUSH")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();
}

#[test]
fn every_script_has_a_distinct_name() {
    let names: Vec<_> = ScriptName::ALL.iter().map(|name| name.as_str()).collect();

    assert_eq!(
        names,
        [
            "now",
            "migrate",
            "put_revision",
            "delete_contract",
            "contracts",
            "revision",
            "revisions",
            "node_heartbeat",
            "node_leave",
            "nodes",
            "acquire_sampler",
            "release_sampler",
            "cluster_counts",
            "register",
            "renew",
            "deregister",
            "members",
            "registrations",
            "admit",
            "dispatch",
            "dispatch_and_claim",
            "claim",
            "call",
            "call_status",
            "complete",
            "resolve",
            "progress",
            "cancel",
            "claim_expired",
            "result",
            "branch_results",
            "ack_expired",
            "release_expired",
            "sweep_calls",
            "sweep_results",
            "sweep_registrations",
            "sweep_nodes",
            "calls",
            "sweep_dedup",
            "sweep_quotas",
            "dedup_record",
            "wait",
            "grant",
            "stream_state",
            "append",
            "stream_read",
            "sweep_streams",
            "append_audit",
            "audit",
            "sweep_audit",
            "sweep_revisions",
            "put_dek",
            "dek",
            "reserve_quota",
            "confirm_quota",
            "release_quota",
            "free_place",
            "slot_holds",
            "fence_admission",
            "close_ops",
            "ops_closed_for",
            "reopen_ops",
            "reclaim_ops",
            "look_for_live_call",
            "clear_lapsed_op_closures",
            "take_credit",
            "give_credit",
            "spend_credits",
            "settle_credits",
            "free_credits",
            "lock_group",
            "unlock_group",
            "group_running",
            "open_claim_anchor",
            "settle_claim_anchor",
        ]
    );
}

#[test]
fn a_script_is_the_time_prelude_the_constants_the_shared_declarations_it_reaches_and_its_body() {
    let scripts = Scripts::new(TimeSource::Redis, &KeyPrefix::new("ab").unwrap());

    let now = scripts.script(ScriptName::Now);

    assert_eq!(
        now.source,
        format!(
            "{}\nlocal P = \"\\97\\98\"\nlocal MAX_EXACT_INTEGER = 9007199254740992\nlocal MAX_REVISION = 4294967295\n\n\n{}",
            include_str!("scripts/time_redis.lua"),
            include_str!("scripts/now.lua")
        )
    );
}

fn lines_reading_arguments_beyond_what_the_caller_sent(source: &str) -> Vec<String> {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .filter(|line| {
            line.contains("#ARGV")
                || (line.contains("ARGV[") && line.contains("] or ") && !line.contains("ARG_COUNT"))
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn no_script_counts_its_arguments_or_defaults_one_it_may_not_have_been_sent() {
    let mut offending = Vec::new();
    for name in ScriptName::ALL {
        for line in lines_reading_arguments_beyond_what_the_caller_sent(name.body()) {
            offending.push(format!("{}: {line}", name.as_str()));
        }
    }
    for line in
        lines_reading_arguments_beyond_what_the_caller_sent(include_str!("scripts/shared.lua"))
    {
        offending.push(format!("shared: {line}"));
    }

    assert_eq!(offending, Vec::<String>::new());
}

#[test]
fn a_script_reads_its_optional_trailing_arguments_only_within_the_count_the_caller_sent() {
    for (name, optional) in [
        (ScriptName::Claim, "ARGV[10]"),
        (ScriptName::DispatchAndClaim, "ARGV[20]"),
    ] {
        let reads: Vec<&str> = name
            .body()
            .lines()
            .filter(|line| line.contains(optional) && !line.trim_start().starts_with("--"))
            .collect();
        assert!(
            !reads.is_empty() && reads.iter().all(|line| line.contains("ARG_COUNT")),
            "{}: {reads:?}",
            name.as_str()
        );
    }
    let mode_reads: Vec<&str> = ScriptName::Admit
        .body()
        .lines()
        .filter(|line| line.starts_with("local mode ="))
        .collect();
    assert!(
        !mode_reads.is_empty() && mode_reads.iter().all(|line| line.contains("ARG_COUNT")),
        "admit: {mode_reads:?}"
    );
}

#[test]
fn the_time_prelude_says_how_many_arguments_the_caller_sent() {
    let prelude = TimeSource::Redis.prelude(&prefix());

    assert!(prelude.contains("local ARG_COUNT = #ARGV\n"), "{prelude}");
}

#[cfg(feature = "test-clock")]
#[test]
fn the_injected_time_prelude_leaves_the_time_it_is_given_out_of_the_count() {
    let clock = std::sync::Arc::new(ostrel_backend::ManualClock::new(crate::test_support::ts(1)));
    let prelude = TimeSource::Injected(clock).prelude(&prefix());

    assert!(
        prelude.contains("local ARG_COUNT = #ARGV - 1\n"),
        "{prelude}"
    );
}

#[test]
fn a_script_carries_the_shared_functions_it_calls_and_not_those_it_does_not() {
    let scripts = Scripts::new(TimeSource::Redis, &prefix());

    let admit = &scripts.script(ScriptName::Admit).source;
    let call_status = &scripts.script(ScriptName::CallStatus).source;

    assert!(admit.contains("local function purge_call("));
    assert!(admit.contains("local function reconcile_parties("));
    assert!(call_status.contains("local function has_expired("));
    assert!(!call_status.contains("local function purge_call("));
    assert!(!call_status.contains("local function reconcile_parties("));
}

#[test]
fn a_shared_function_a_script_reaches_only_through_another_is_carried() {
    let scripts = Scripts::new(TimeSource::Redis, &prefix());

    let admit = &scripts.script(ScriptName::Admit).source;

    assert!(
        admit.contains("local function streams("),
        "admit calls reconcile_parties, which calls streams"
    );
    assert!(admit.contains("local function attempt_field("));
    assert!(admit.contains("local keys = {"));
}

#[test]
fn scripts_built_for_different_prefixes_differ() {
    let first = Scripts::new(TimeSource::Redis, &KeyPrefix::new("a:").unwrap());
    let second = Scripts::new(TimeSource::Redis, &KeyPrefix::new("b:").unwrap());

    assert_ne!(
        first.script(ScriptName::Now).sha,
        second.script(ScriptName::Now).sha
    );
}

#[test]
fn a_lua_string_literal_escapes_every_byte() {
    assert_eq!(lua_string_literal(""), "\"\"");
    assert_eq!(
        lua_string_literal("a\"\\\n]]"),
        "\"\\97\\34\\92\\10\\93\\93\""
    );
    assert_eq!(lua_string_literal("é"), "\"\\195\\169\"");
}

#[cfg(feature = "step-log")]
#[test]
fn the_ids_a_step_is_traced_with_are_not_sent_and_do_not_make_arguments_differ() {
    let plain = ScriptArgs::new().text("a").bytes(&[0, 255]).text(2);

    let traced = ScriptArgs::new()
        .text("a")
        .traced(&"call-1")
        .bytes(&[0, 255])
        .text(2)
        .traced(&"claim-9");

    assert_eq!(traced.0, plain.0, "what the script is invoked with");
    assert_eq!(traced, plain);
}

#[test]
fn script_args_are_sent_as_given_and_lists_carry_their_length() {
    let args = ScriptArgs::new()
        .text(7)
        .bytes(&[0, 255])
        .list(["x", "y"].iter());

    assert_eq!(
        args.0,
        [
            b"7".to_vec(),
            vec![0, 255],
            b"2".to_vec(),
            b"x".to_vec(),
            b"y".to_vec()
        ]
    );
    assert_eq!(
        format!("{args:?}"),
        "[\"7\", \"\\0\u{fffd}\", \"2\", \"x\", \"y\"]"
    );
}

#[tokio::test]
async fn a_prefix_of_any_bytes_names_the_keys_scripts_write() {
    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let prefix = KeyPrefix::new("q\"uote\\back\nline]]:").unwrap();
    let scripts = Scripts::new(TimeSource::Redis, &prefix);
    let mut connection = pool.connection().await.unwrap();

    redis::cmd("ZADD")
        .arg("q\"uote\\back\nline]]:nodes")
        .arg(1)
        .arg("marker")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();
    let removed: redis::Value = scripts
        .run(
            &mut connection,
            ScriptName::NodeLeave,
            &[],
            &ScriptArgs::new()
                .text("marker")
                .text("NodeLease")
                .text("marker"),
        )
        .await
        .unwrap();

    assert_eq!(
        removed,
        redis::Value::Array(vec![redis::Value::BulkString(b"ok".to_vec())])
    );
    let keys: Vec<String> = redis::cmd("KEYS")
        .arg("*")
        .query_async(&mut redis.admin().await)
        .await
        .unwrap();
    assert_eq!(
        keys,
        Vec::<String>::new(),
        "the script removed the marker it found under the prefix"
    );
}

#[test]
fn a_script_is_identified_by_the_sha1_of_its_source() {
    let scripts = Scripts::new(TimeSource::Redis, &prefix());

    for name in ScriptName::ALL {
        let script = scripts.script(name);
        assert_eq!(script.sha, redis::Script::new(&script.source).get_hash());
        assert_eq!(script.sha.len(), 40);
    }
}

#[tokio::test]
async fn loads_every_script_into_redis() {
    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let scripts = Scripts::new(TimeSource::Redis, &prefix());

    scripts
        .load_all(&mut pool.connection().await.unwrap())
        .await
        .unwrap();

    assert_eq!(
        loaded(&redis, &scripts).await,
        [true; ScriptName::ALL.len()]
    );
}

#[tokio::test]
async fn reports_the_script_redis_refuses_to_load() {
    let redis = TestRedis::start().await;
    redis
        .add_user("ostrel", "pw", &["~*", "&*", "+@all", "-script"])
        .await;
    let pool = CommandPool::open(
        RedisTarget::standalone(&redis.url_for("ostrel", "pw")).unwrap(),
        NonZeroU32::new(1).unwrap(),
        crate::test_support::COMMAND_TIMEOUT,
    )
    .await
    .unwrap();
    let scripts = Scripts::new(TimeSource::Redis, &prefix());

    let error = scripts
        .load_all(&mut pool.connection().await.unwrap())
        .await
        .unwrap_err();

    let ConnectError::ScriptLoad { script, source } = &error else {
        panic!("expected a script load failure, got {error:?}");
    };
    assert_eq!(*script, "now");
    assert_eq!(
        source.to_string(),
        "NoPerm: this user has no permissions to run the 'script|load' command"
    );
}

#[tokio::test]
async fn reloads_a_script_redis_has_forgotten() {
    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let scripts = Scripts::new(TimeSource::Redis, &prefix());
    let mut connection = pool.connection().await.unwrap();
    scripts.load_all(&mut connection).await.unwrap();
    flush_scripts(&redis).await;

    let now: i64 = scripts
        .run(&mut connection, ScriptName::Now, &[], &ScriptArgs::new())
        .await
        .unwrap();

    assert!(now > 0);
    let mut only_now_reloaded = [false; ScriptName::ALL.len()];
    only_now_reloaded[0] = true;
    assert_eq!(loaded(&redis, &scripts).await, only_now_reloaded);
}

#[tokio::test]
async fn scripts_read_a_wall_clock_reading_of_redis() {
    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let scripts = Scripts::new(TimeSource::Redis, &prefix());
    let mut connection = pool.connection().await.unwrap();

    let now: i64 = scripts
        .run(&mut connection, ScriptName::Now, &[], &ScriptArgs::new())
        .await
        .unwrap();

    crate::test_support::assert_is_a_wall_clock_reading(now);
}

#[tokio::test]
async fn under_redis_time_a_time_argument_is_ignored() {
    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let scripts = Scripts::new(TimeSource::Redis, &prefix());
    let mut connection = pool.connection().await.unwrap();

    let now: i64 = scripts
        .run(
            &mut connection,
            ScriptName::Now,
            &[],
            &ScriptArgs::new().text(42),
        )
        .await
        .unwrap();

    crate::test_support::assert_is_a_wall_clock_reading(now);
}

#[tokio::test]
async fn a_failing_script_reports_the_redis_error() {
    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let scripts = Scripts::new(TimeSource::Redis, &prefix());
    let mut connection = pool.connection().await.unwrap();

    let error = scripts
        .run::<Option<String>>(
            &mut connection,
            ScriptName::Migrate,
            &[],
            &ScriptArgs::new(),
        )
        .await
        .unwrap_err();
    let script = scripts.script(ScriptName::Migrate);
    let failing_line = script
        .source
        .lines()
        .position(|line| line == "local previous = redis.call('GET', KEYS[1])")
        .unwrap()
        + 1;
    assert_eq!(
        error.kind(),
        ErrorKind::Server(ServerErrorKind::ResponseError)
    );
    assert_eq!(
        error.detail(),
        Some(
            format!(
                "Lua redis lib command arguments must be strings or integers script: {}, on @user_script:{failing_line}.",
                script.sha
            )
            .as_str()
        )
    );
}

#[cfg(feature = "test-clock")]
#[tokio::test]
async fn under_an_injected_clock_scripts_read_the_clock() {
    use std::sync::Arc;

    use ostrel_backend::ManualClock;
    use ostrel_values::Ts;

    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let clock = Arc::new(ManualClock::new(Ts::try_from(1_000).unwrap()));
    let scripts = Scripts::new(TimeSource::Injected(clock), &prefix());
    let mut connection = pool.connection().await.unwrap();

    let now: i64 = scripts
        .run(&mut connection, ScriptName::Now, &[], &ScriptArgs::new())
        .await
        .unwrap();

    assert_eq!(now, 1_000);
}
