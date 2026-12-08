use std::num::NonZeroU32;

use super::*;
use crate::connection::CommandPool;
use crate::settings::RedisTarget;
use crate::test_support::TestRedis;

/// The only thing that ends a command to a server that is paused for good: it bounds that command alone, never
/// the connect or the pool opened before the pause.
const SHORT_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(100);
/// Milliseconds: an hour, which no test outlives, so the server never answers the command.
const PAUSED_FOR_GOOD: u64 = 3_600_000;

async fn check(url: &str) -> Result<EvictionPolicy, ConnectError> {
    let pool = CommandPool::open(
        RedisTarget::standalone(url).unwrap(),
        NonZeroU32::new(1).unwrap(),
        crate::test_support::COMMAND_TIMEOUT,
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
    let ConnectError::EvictionPolicy { policy } = &error else {
        panic!("expected the eviction policy to be refused, got {error:?}");
    };
    assert_eq!(policy, "allkeys-lru");
}

#[tokio::test]
async fn cannot_verify_the_policy_without_permission_to_read_config() {
    let redis = TestRedis::start().await;
    redis
        .add_user("ostrel", "pw", &["~*", "&*", "+@all", "-config"])
        .await;
    let policy = check(&redis.url_for("ostrel", "pw")).await.unwrap();

    let EvictionPolicy::Unverified { reason } = &policy else {
        panic!("expected an unverified policy, got {policy:?}");
    };
    assert_eq!(
        reason.to_string(),
        "NoPerm: this user has no permissions to run the 'config|get' command"
    );
}

#[tokio::test]
async fn cannot_verify_the_policy_when_the_config_command_is_disabled() {
    let redis = TestRedis::start_with(&["--rename-command", "CONFIG", "hidden-config"]).await;
    let policy = check(&redis.url).await.unwrap();

    let EvictionPolicy::Unverified { reason } = &policy else {
        panic!("expected an unverified policy, got {policy:?}");
    };
    assert_eq!(
        reason.to_string(),
        "ResponseError: unknown command 'CONFIG', with args beginning with: 'GET' 'maxmemory-policy' "
    );
}

#[tokio::test]
async fn fails_when_the_policy_cannot_be_read_for_another_reason() {
    let redis = TestRedis::start().await;
    let pool = CommandPool::open(
        RedisTarget::standalone(&redis.url).unwrap(),
        NonZeroU32::new(1).unwrap(),
        crate::test_support::COMMAND_TIMEOUT,
    )
    .await
    .unwrap();
    let mut connection = pool.connection().await.unwrap();
    connection.answer_within(SHORT_TIMEOUT);
    redis::cmd("CLIENT")
        .arg("PAUSE")
        .arg(PAUSED_FOR_GOOD)
        .arg("ALL")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();

    let error = check_eviction_policy(&mut connection).await.unwrap_err();
    let ConnectError::EvictionPolicyUnreadable { source } = &error else {
        panic!("expected the policy to be unreadable, got {error:?}");
    };
    assert!(source.is_timeout(), "{source}");
}
