use super::{Condition, Report, ViolationKind};
use crate::{BackendConfig, BackendKind, RedisConfig, RedisMode};

pub(super) fn check(backend: &BackendConfig, report: &mut Report) {
    match (backend.kind, &backend.redis) {
        (BackendKind::Redis, None) => report.push(
            "backend.redis",
            ViolationKind::Required {
                when: Condition::BackendKindIs(BackendKind::Redis),
            },
        ),
        (BackendKind::Memory, Some(_)) => report.push(
            "backend.redis",
            ViolationKind::NotAllowed {
                when: Condition::BackendKindIs(BackendKind::Memory),
            },
        ),
        (BackendKind::Redis, Some(_)) | (BackendKind::Memory, None) => {}
    }
    if let Some(redis) = &backend.redis {
        check_redis(redis, report);
    }
}

fn check_redis(redis: &RedisConfig, report: &mut Report) {
    match (redis.mode, &redis.sentinel) {
        (RedisMode::Sentinel, None) => report.push(
            "backend.redis.sentinel",
            ViolationKind::Required {
                when: Condition::RedisModeIs(RedisMode::Sentinel),
            },
        ),
        (RedisMode::Standalone, Some(_)) => report.push(
            "backend.redis.sentinel",
            ViolationKind::NotAllowed {
                when: Condition::RedisModeIs(RedisMode::Standalone),
            },
        ),
        (RedisMode::Sentinel, Some(_)) | (RedisMode::Standalone, None) => {}
    }
    if let Some(sentinel) = &redis.sentinel {
        report.non_empty("backend.redis.sentinel.master_name", &sentinel.master_name);
        if sentinel.nodes.is_empty() {
            report.push("backend.redis.sentinel.nodes", ViolationKind::Empty);
        }
    }
    report.positive("backend.redis.pool_size", redis.pool_size);
    report.positive("backend.redis.pubsub_connections", redis.pubsub_connections);
    report.positive_duration("backend.redis.command_timeout", redis.command_timeout);
    if !redis.tls.enabled {
        let tls_disabled = ViolationKind::NotAllowed {
            when: Condition::RedisTlsDisabled,
        };
        if redis.tls.ca_file.is_some() {
            report.push("backend.redis.tls.ca_file", tls_disabled.clone());
        }
        if redis.tls.client_cert.is_some() {
            report.push("backend.redis.tls.client_cert", tls_disabled.clone());
        }
        if redis.tls.insecure_skip_verify {
            report.push("backend.redis.tls.insecure_skip_verify", tls_disabled);
        }
    }
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
