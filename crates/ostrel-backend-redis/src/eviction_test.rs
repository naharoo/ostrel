use std::num::NonZeroU32;
use std::time::Duration;

use super::*;
use crate::connection::CommandPool;
use crate::settings::RedisTarget;
use crate::test_support::TestRedis;

async fn check(url: &str) -> Result<EvictionPolicy, ConnectError> {
    let pool = CommandPool::open(
        RedisTarget::standalone(url).unwrap(),
        NonZeroU32::new(1).unwrap(),
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    check_eviction_policy(&mut pool.connection().await.unwrap()).await
}

#[tokio::test]
async fn accepts_a_redis_that_never_evicts() {
    let redis = TestRedis::start().await;

    let policy = check(&redis.url).await.unwrap();

    assert_eq!(policy, EvictionPolicy::NoEviction);
}

#[tokio::test]
async fn refuses_a_redis_that_evicts() {
    let redis = TestRedis::start_with(&["--maxmemory-policy", "allkeys-lru"]).await;

    let error = check(&redis.url).await.unwrap_err();

    assert!(
        matches!(&error, ConnectError::EvictionPolicy { policy } if policy == "allkeys-lru"),
        "{error:?}"
    );
}

#[tokio::test]
async fn cannot_verify_the_policy_without_permission_to_read_config() {
    let redis = TestRedis::start().await;
    redis
        .add_user("ostrel", "pw", &["~*", "&*", "+@all", "-config"])
        .await;

    let policy = check(&redis.url_for("ostrel", "pw")).await.unwrap();

    assert!(
        matches!(policy, EvictionPolicy::Unverified { .. }),
        "{policy:?}"
    );
}

#[tokio::test]
async fn cannot_verify_the_policy_when_the_config_command_is_disabled() {
    let redis = TestRedis::start_with(&["--rename-command", "CONFIG", "hidden-config"]).await;

    let policy = check(&redis.url).await.unwrap();

    assert!(
        matches!(policy, EvictionPolicy::Unverified { .. }),
        "{policy:?}"
    );
}

#[tokio::test]
async fn fails_when_the_policy_cannot_be_read_for_another_reason() {
    let redis = TestRedis::start().await;
    let pool = CommandPool::open(
        RedisTarget::standalone(&redis.url).unwrap(),
        NonZeroU32::new(1).unwrap(),
        Duration::from_millis(200),
    )
    .await
    .unwrap();
    let mut connection = pool.connection().await.unwrap();
    redis::cmd("CLIENT")
        .arg("PAUSE")
        .arg(1_000)
        .arg("ALL")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();

    let error = check_eviction_policy(&mut connection).await.unwrap_err();

    assert!(
        matches!(error, ConnectError::EvictionPolicyUnreadable { .. }),
        "{error:?}"
    );
}
