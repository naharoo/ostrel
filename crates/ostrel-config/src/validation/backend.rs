use super::{Condition, Report, ViolationKind};
use ostrel_gateway_proto::identifiers::SLOT_COUNT;
use ostrel_values::{DELETION_OPS_BUDGET, MAX_CLOSURE_LEASE, deletion_lease};

use crate::{
    BackendConfig, BackendKind, BackendTlsConfig, PostgresConfig, RedisConfig, RedisEndpoint,
    RedisMode, SentinelConfig,
};

/// The most listen connections of a Postgres deployment: the Postgres channels its notices travel on are sixteen, and
/// a connection past the last would listen on nothing.
pub const MAX_POSTGRES_LISTEN_CONNECTIONS: u32 = 16;

pub(super) fn check(backend: &BackendConfig, report: &mut Report) {
    check_section(
        backend.kind,
        BackendKind::Redis,
        backend.redis.is_some(),
        "backend.redis",
        report,
    );
    check_section(
        backend.kind,
        BackendKind::Postgres,
        backend.postgres.is_some(),
        "backend.postgres",
        report,
    );
    if let Some(redis) = &backend.redis {
        check_redis(redis, report);
    }
    if let Some(postgres) = &backend.postgres {
        check_postgres(postgres, report);
    }
}

/// The section of `section_kind` is required by that kind and allowed under no other.
fn check_section(
    kind: BackendKind,
    section_kind: BackendKind,
    present: bool,
    key: &str,
    report: &mut Report,
) {
    let when = Condition::BackendKindIs(kind);
    match (kind == section_kind, present) {
        (true, false) => report.push(key, ViolationKind::Required { when }),
        (false, true) => report.push(key, ViolationKind::NotAllowed { when }),
        (true, true) | (false, false) => {}
    }
}

fn check_redis(redis: &RedisConfig, report: &mut Report) {
    check_connections(redis, report);
    check_shards(&redis.endpoints, report);
    report.positive("backend.redis.pubsub_connections", redis.pubsub_connections);
    report.positive_duration("backend.redis.command_timeout", redis.command_timeout);
    check_deletion_lease(redis, report);
}

/// What identifies and connects to each Redis server. An option a shard sets is checked under the shard's own key,
/// an option it inherits from the section once under the section's key, however many shards inherit it. A shard that
/// sets its own mode, or its own sentinel against the section's mode, is named with the shard's key, since the
/// shard's choice is what conflicts.
fn check_connections(redis: &RedisConfig, report: &mut Report) {
    let endpoints = redis.endpoints.as_slice();
    if endpoints
        .iter()
        .any(|endpoint| endpoint.pool_size.is_none())
    {
        report.positive("backend.redis.pool_size", redis.pool_size);
    }
    if let Some(sentinel) = &redis.sentinel
        && endpoints.iter().any(|endpoint| endpoint.sentinel.is_none())
    {
        check_sentinel("backend.redis", sentinel, report);
    }
    if endpoints.iter().any(|endpoint| endpoint.tls.is_none()) {
        check_tls(
            "backend.redis",
            &redis.tls,
            Condition::RedisTlsDisabled,
            report,
        );
    }
    let mut section_mode_faulted = false;
    for (index, endpoint) in endpoints.iter().enumerate() {
        let scope = format!("backend.redis.shards[{index}]");
        if let Some(pool_size) = endpoint.pool_size {
            report.positive(format!("{scope}.pool_size"), pool_size);
        }
        if let Some(sentinel) = &endpoint.sentinel {
            check_sentinel(&scope, sentinel, report);
        }
        if let Some(tls) = &endpoint.tls {
            check_tls(&scope, tls, Condition::RedisShardTlsDisabled, report);
        }
        let options = redis.options_of(endpoint);
        let inherits_both = endpoint.mode.is_none() && endpoint.sentinel.is_none();
        let (section_scope, mode_is): (bool, fn(RedisMode) -> Condition) = if inherits_both {
            (true, Condition::RedisModeIs)
        } else {
            (false, Condition::RedisShardModeIs)
        };
        let kind = match (options.mode, options.sentinel) {
            (RedisMode::Sentinel, None) => ViolationKind::Required {
                when: mode_is(RedisMode::Sentinel),
            },
            (RedisMode::Standalone, Some(_)) => ViolationKind::NotAllowed {
                when: mode_is(RedisMode::Standalone),
            },
            (RedisMode::Sentinel, Some(_)) | (RedisMode::Standalone, None) => continue,
        };
        match (section_scope, section_mode_faulted) {
            (true, true) => {}
            (true, false) => {
                section_mode_faulted = true;
                report.push("backend.redis.sentinel", kind);
            }
            (false, _) => report.push(format!("{scope}.sentinel"), kind),
        }
    }
}

fn check_sentinel(scope: &str, sentinel: &SentinelConfig, report: &mut Report) {
    report.non_empty(
        format!("{scope}.sentinel.master_name"),
        &sentinel.master_name,
    );
    if sentinel.nodes.is_empty() {
        report.push(format!("{scope}.sentinel.nodes"), ViolationKind::Empty);
    }
}

fn check_tls(scope: &str, tls: &BackendTlsConfig, tls_disabled: Condition, report: &mut Report) {
    if tls.enabled {
        return;
    }
    let not_allowed = ViolationKind::NotAllowed { when: tls_disabled };
    if tls.ca_file.is_some() {
        report.push(format!("{scope}.tls.ca_file"), not_allowed.clone());
    }
    if tls.client_cert.is_some() {
        report.push(format!("{scope}.tls.client_cert"), not_allowed.clone());
    }
    if tls.insecure_skip_verify {
        report.push(format!("{scope}.tls.insecure_skip_verify"), not_allowed);
    }
}

const SCHEMA_MAX_BYTES: usize = 63;
const RESERVED_SCHEMA_PREFIX: &str = "pg_";

fn is_plain_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    let starts_well = bytes
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first == b'_');
    starts_well
        && name.len() <= SCHEMA_MAX_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        && !name.starts_with(RESERVED_SCHEMA_PREFIX)
}

fn check_postgres(postgres: &PostgresConfig, report: &mut Report) {
    if postgres.schema.is_empty() {
        report.push("backend.postgres.schema", ViolationKind::Empty);
    } else if !is_plain_identifier(&postgres.schema) {
        report.push("backend.postgres.schema", ViolationKind::InvalidIdentifier);
    }
    report.positive("backend.postgres.pool_size", postgres.pool_size);
    report.positive_duration("backend.postgres.command_timeout", postgres.command_timeout);
    if !postgres.tls.enabled {
        let tls_disabled = ViolationKind::NotAllowed {
            when: Condition::PostgresTlsDisabled,
        };
        if postgres.tls.ca_file.is_some() {
            report.push("backend.postgres.tls.ca_file", tls_disabled.clone());
        }
        if postgres.tls.client_cert.is_some() {
            report.push("backend.postgres.tls.client_cert", tls_disabled.clone());
        }
        if postgres.tls.insecure_skip_verify {
            report.push("backend.postgres.tls.insecure_skip_verify", tls_disabled);
        }
    }
    let notifications = &postgres.notifications;
    if notifications.enabled {
        if let Some(connections) = notifications.connections {
            report.positive("backend.postgres.notifications.connections", connections);
            if connections > MAX_POSTGRES_LISTEN_CONNECTIONS {
                report.push(
                    "backend.postgres.notifications.connections",
                    ViolationKind::TooLarge {
                        limit: u64::from(MAX_POSTGRES_LISTEN_CONNECTIONS),
                    },
                );
            }
        }
    } else {
        let notifications_disabled = ViolationKind::NotAllowed {
            when: Condition::PostgresNotificationsDisabled,
        };
        if notifications.url.is_some() {
            report.push(
                "backend.postgres.notifications.url",
                notifications_disabled.clone(),
            );
        }
        if notifications.connections.is_some() {
            report.push(
                "backend.postgres.notifications.connections",
                notifications_disabled,
            );
        }
    }
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;

/// One endpoint is the plain `url`; only a list can be empty, repeat an endpoint or outnumber the slots.
fn check_deletion_lease(redis: &RedisConfig, report: &mut Report) {
    let Ok(shards) = u16::try_from(redis.endpoints.len()) else {
        return;
    };
    if shards > 1
        && deletion_lease(redis.command_timeout.into(), shards, DELETION_OPS_BUDGET).is_none()
    {
        report.push(
            "backend.redis.command_timeout",
            ViolationKind::TooLongForContractDeletion {
                shards,
                limit_secs: MAX_CLOSURE_LEASE.as_secs(),
            },
        );
    }
}

fn check_shards(endpoints: &[RedisEndpoint], report: &mut Report) {
    if endpoints.is_empty() {
        report.push("backend.redis.shards", ViolationKind::Empty);
    }
    if endpoints.len() > usize::from(SLOT_COUNT) {
        report.push(
            "backend.redis.shards",
            ViolationKind::TooLarge {
                limit: u64::from(SLOT_COUNT),
            },
        );
    }
    for (index, endpoint) in endpoints.iter().enumerate() {
        if let Some(first) = endpoints
            .iter()
            .take(index)
            .position(|earlier| earlier.url == endpoint.url)
        {
            report.push(
                format!("backend.redis.shards[{index}].url"),
                ViolationKind::Duplicate {
                    first_key: format!("backend.redis.shards[{first}].url"),
                },
            );
        }
    }
}
