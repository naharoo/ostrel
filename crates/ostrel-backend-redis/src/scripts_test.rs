use std::num::NonZeroU32;
use std::time::Duration;

use super::*;
use crate::connection::CommandPool;
use crate::settings::RedisTarget;
use crate::test_support::TestRedis;
use crate::time::TimeSource;

async fn open(redis: &TestRedis) -> CommandPool {
    CommandPool::open(
        RedisTarget::standalone(&redis.url).unwrap(),
        NonZeroU32::new(1).unwrap(),
        Duration::from_secs(2),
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

async fn redis_time_micros(redis: &TestRedis) -> i64 {
    let (seconds, micros): (i64, i64) = redis::cmd("TIME")
        .query_async(&mut redis.admin().await)
        .await
        .unwrap();
    seconds * 1_000_000 + micros
}

#[test]
fn every_script_has_a_distinct_name() {
    let names: Vec<_> = ScriptName::ALL.iter().map(|name| name.as_str()).collect();

    assert_eq!(names, ["now", "migrate"]);
}

#[test]
fn a_script_is_the_time_prelude_followed_by_its_body() {
    let scripts = Scripts::new(TimeSource::Redis);

    let now = scripts.script(ScriptName::Now);

    assert_eq!(
        now.source,
        format!(
            "{}\n{}",
            include_str!("scripts/time_redis.lua"),
            include_str!("scripts/now.lua")
        )
    );
}

#[test]
fn a_script_is_identified_by_the_sha1_of_its_source() {
    let scripts = Scripts::new(TimeSource::Redis);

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
    let scripts = Scripts::new(TimeSource::Redis);

    scripts
        .load_all(&mut pool.connection().await.unwrap())
        .await
        .unwrap();

    assert_eq!(loaded(&redis, &scripts).await, [true, true]);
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
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    let scripts = Scripts::new(TimeSource::Redis);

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
    let scripts = Scripts::new(TimeSource::Redis);
    let mut connection = pool.connection().await.unwrap();
    scripts.load_all(&mut connection).await.unwrap();
    flush_scripts(&redis).await;

    let now: i64 = scripts
        .run(&mut connection, ScriptName::Now, &[], &[])
        .await
        .unwrap();

    assert!(now > 0);
    assert_eq!(loaded(&redis, &scripts).await, [true, false]);
}

#[tokio::test]
async fn scripts_read_redis_time() {
    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let scripts = Scripts::new(TimeSource::Redis);
    let mut connection = pool.connection().await.unwrap();

    let before = redis_time_micros(&redis).await;
    let now: i64 = scripts
        .run(&mut connection, ScriptName::Now, &[], &[])
        .await
        .unwrap();
    let after = redis_time_micros(&redis).await;

    assert!(
        before <= now && now <= after,
        "{before} <= {now} <= {after}"
    );
}

#[tokio::test]
async fn under_redis_time_a_time_argument_is_ignored() {
    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let scripts = Scripts::new(TimeSource::Redis);
    let mut connection = pool.connection().await.unwrap();

    let before = redis_time_micros(&redis).await;
    let now: i64 = scripts
        .run(&mut connection, ScriptName::Now, &[], &["42".to_owned()])
        .await
        .unwrap();

    assert!(now >= before, "{now} >= {before}");
}

#[tokio::test]
async fn a_failing_script_reports_the_redis_error() {
    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let scripts = Scripts::new(TimeSource::Redis);
    let mut connection = pool.connection().await.unwrap();

    let error = scripts
        .run::<Option<String>>(&mut connection, ScriptName::Migrate, &[], &[])
        .await
        .unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Server(ServerErrorKind::ResponseError)
    );
    assert_eq!(
        error.detail(),
        Some(
            format!(
                "Lua redis lib command arguments must be strings or integers script: {}, on @user_script:6.",
                scripts.script(ScriptName::Migrate).sha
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
    use ostrel_proto::identifiers::Ts;

    let redis = TestRedis::start().await;
    let pool = open(&redis).await;
    let clock = Arc::new(ManualClock::new(Ts::try_from(1_000).unwrap()));
    let scripts = Scripts::new(TimeSource::Injected(clock));
    let mut connection = pool.connection().await.unwrap();

    let now: i64 = scripts
        .run(&mut connection, ScriptName::Now, &[], &[])
        .await
        .unwrap();

    assert_eq!(now, 1_000);
}
