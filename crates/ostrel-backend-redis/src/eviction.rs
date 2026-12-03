use std::collections::HashMap;

use redis::{ErrorKind, RedisError, RedisResult, ServerErrorKind};

use crate::connection::PooledConnection;
use crate::error::ConnectError;

const POLICY: &str = "maxmemory-policy";

/// What the node learned about Redis eviction at startup.
#[derive(Debug, PartialEq)]
pub(crate) enum EvictionPolicy {
    NoEviction,
    /// Managed Redis services often forbid `CONFIG`; the operator is then responsible for `noeviction`.
    Unverified {
        reason: RedisError,
    },
}

/// Eviction silently deletes Backend state, so any policy but `noeviction` is refused.
pub(crate) async fn check_eviction_policy(
    connection: &mut PooledConnection<'_>,
) -> Result<EvictionPolicy, ConnectError> {
    let reply: RedisResult<HashMap<String, String>> = connection
        .query(redis::cmd("CONFIG").arg("GET").arg(POLICY))
        .await;
    match reply {
        Ok(mut config) => {
            let policy = config.remove(POLICY).unwrap_or_default();
            if policy == "noeviction" {
                Ok(EvictionPolicy::NoEviction)
            } else {
                Err(ConnectError::EvictionPolicy { policy })
            }
        }
        Err(reason) if config_is_forbidden(&reason) => Ok(EvictionPolicy::Unverified { reason }),
        Err(source) => Err(ConnectError::EvictionPolicyUnreadable { source }),
    }
}

/// Forbidden by an ACL, or disabled by renaming the command away.
fn config_is_forbidden(error: &RedisError) -> bool {
    error.kind() == ErrorKind::Server(ServerErrorKind::NoPerm)
        || (error.kind() == ErrorKind::Server(ServerErrorKind::ResponseError)
            && error
                .detail()
                .is_some_and(|detail| detail.starts_with("unknown command")))
}

#[cfg(test)]
#[path = "eviction_test.rs"]
mod eviction_test;
