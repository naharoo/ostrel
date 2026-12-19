use ostrel_gateway_proto::frame_bounds::{BOUNDED_FIELDS_BYTES, INVOCATION_FIXED_FIELDS_BYTES};

use super::{Condition, Report, UniqueNames, UserTokens, ViolationKind};
use crate::{
    ClusterConfig, HostPort, HttpListenerConfig, ListenerConfig, ListenerKind, MetadataConfig,
};

pub(super) fn check_listeners(
    config: &ClusterConfig,
    user_tokens: UserTokens,
    report: &mut Report,
) {
    if config.listeners.is_empty() {
        report.push("listeners", ViolationKind::Empty);
    }
    let mut names = UniqueNames::default();
    let trusts_a_user_issuer = user_tokens == UserTokens::ReadUnverified
        || config
            .auth
            .user
            .as_ref()
            .is_some_and(|user| !user.issuers.is_empty());
    for (index, listener) in config.listeners.iter().enumerate() {
        let key = format!("listeners[{index}]");
        names.check(report, format!("{key}.name"), &listener.name);
        check_listener(&key, listener, trusts_a_user_issuer, report);
        if listener.kind == ListenerKind::Grpc {
            check_message_limit(&key, listener, config, report);
        }
    }
    check_bind_conflicts(config, report);
}

pub(super) fn check_client_auth_section(config: &ClusterConfig, report: &mut Report) {
    if config.auth.client.is_some() {
        return;
    }
    for (index, listener) in config.listeners.iter().enumerate() {
        if listener.require_client_auth {
            report.push(
                format!("listeners[{index}].require_client_auth"),
                ViolationKind::NeedsSection {
                    section: "auth.client",
                },
            );
        }
    }
}

fn check_listener(
    key: &str,
    listener: &ListenerConfig,
    trusts_a_user_issuer: bool,
    report: &mut Report,
) {
    report.non_empty_list(format!("{key}.expose"), &listener.expose);
    for (index, label) in listener.expose.iter().enumerate() {
        report.non_empty(format!("{key}.expose[{index}]"), label);
    }
    if !listener.require_client_auth {
        if !listener.accept_user_auth {
            report.push(
                format!("{key}.accept_user_auth"),
                ViolationKind::NothingCouldAuthenticate,
            );
        } else if !trusts_a_user_issuer {
            report.push(
                format!("{key}.accept_user_auth"),
                ViolationKind::NeedsSection {
                    section: "auth.user",
                },
            );
        }
    }
    report.positive(format!("{key}.max_connections"), listener.max_connections);
    report.positive(
        format!("{key}.max_concurrent_streams_per_connection"),
        listener.max_concurrent_streams_per_connection,
    );
    report.positive(
        format!("{key}.max_streams_per_user"),
        listener.max_streams_per_user,
    );
    report.positive_duration(
        format!("{key}.keepalive.interval"),
        listener.keepalive.interval,
    );
    report.positive_duration(
        format!("{key}.keepalive.timeout"),
        listener.keepalive.timeout,
    );
    if let Some(http) = &listener.http {
        match listener.kind {
            ListenerKind::Grpc => report.push(
                format!("{key}.http"),
                ViolationKind::NotAllowed {
                    when: Condition::ListenerKindIs(ListenerKind::Grpc),
                },
            ),
            ListenerKind::Http => {}
        }
        check_http(&format!("{key}.http"), http, report);
    }
}

fn check_http(key: &str, http: &HttpListenerConfig, report: &mut Report) {
    report.positive_duration(
        format!("{key}.sse_keepalive_interval"),
        http.sse_keepalive_interval,
    );
    if let Some(max_body_bytes) = http.max_body_bytes {
        report.positive(format!("{key}.max_body_bytes"), max_body_bytes.bytes());
    }
    report.positive(
        format!("{key}.max_event_streams_per_user"),
        u64::from(http.max_event_streams_per_user),
    );
    report.positive_duration(format!("{key}.body_read_timeout"), http.body_read_timeout);
    if let Some(cors) = &http.cors
        && cors.allowed_origins.is_empty()
    {
        report.push(format!("{key}.cors.allowed_origins"), ViolationKind::Empty);
    }
}

/// Every address the node binds — listeners, then `control`, then `ops` — must be distinct. A later
/// bind is reported against the first earlier one it overlaps.
fn check_bind_conflicts(config: &ClusterConfig, report: &mut Report) {
    let binds: Vec<(String, &HostPort)> = config
        .listeners
        .iter()
        .enumerate()
        .map(|(index, listener)| (format!("listeners[{index}].bind"), &listener.bind))
        .chain([
            ("control.bind".to_owned(), &config.control.bind),
            ("ops.bind".to_owned(), &config.ops.bind),
        ])
        .collect();
    for (position, (key, bind)) in binds.iter().enumerate() {
        let earlier = binds.iter().take(position);
        if let Some((other_key, _)) = earlier.into_iter().find(|(_, other)| overlap(bind, other)) {
            report.push(
                key.clone(),
                ViolationKind::BindConflict {
                    other_key: other_key.clone(),
                },
            );
        }
    }
}

/// Port 0 asks the OS for a free port, so it never overlaps. An unspecified host (`0.0.0.0`, `[::]`)
/// binds every interface, so it overlaps any host on the same port; dual-stack sockets make the two
/// unspecified hosts overlap each other too.
fn overlap(first: &HostPort, second: &HostPort) -> bool {
    first.port() != 0
        && first.port() == second.port()
        && (is_unspecified(first.host())
            || is_unspecified(second.host())
            || first.host().eq_ignore_ascii_case(second.host()))
}

fn is_unspecified(host: &str) -> bool {
    matches!(host, "0.0.0.0" | "[::]")
}

pub(super) fn check_default_expose(config: &ClusterConfig, report: &mut Report) {
    for (index, label) in config.defaults.op_policy.expose.iter().enumerate() {
        let key = format!("defaults.op_policy.expose[{index}]");
        if label.is_empty() {
            report.push(key, ViolationKind::Empty);
        } else if !config
            .listeners
            .iter()
            .any(|listener| listener.expose.contains(label))
        {
            report.push(
                key,
                ViolationKind::UnservedLabel {
                    label: label.clone(),
                },
            );
        }
    }
}

/// What a gRPC message adds to the payload it carries, at most: the 5 bytes the gRPC framing puts before every
/// message, and the tag and the length of two nested length-delimited fields (the frame member and the payload
/// field), each a one-byte tag and a length of at most 5 bytes.
const MESSAGE_FRAMING_BYTES: u64 = 5 + 2 * (1 + 5);

/// What sealing a payload adds to it, at most: the envelope's 3 bytes of header, a DEK id of at most 255 bytes,
/// the 12-byte nonce and the 16-byte tag. The floor of `max_message_bytes` counts it, and `ostrel-crypto` pins that
/// a sealed payload never grows by more.
pub const SEALED_PAYLOAD_OVERHEAD_BYTES: u64 = 3 + 255 + 12 + 16;

/// The names an op's frame carries beside its payload, at most: a contract whose op, request, response and declared
/// error names total more is refused (`OP_NAMES_TOO_LONG`).
const OP_NAMES_BYTES: u64 = ostrel_gateway_proto::identifiers::MAX_OP_NAMES_BYTES as u64;

/// What one custom metadata entry adds to a message beside its key and its value: the tag and the length of the
/// entry, and the tag and the length of its key and of its value, each length of at most 2 bytes.
const METADATA_ENTRY_FRAMING_BYTES: u64 = 3 + 2 * 3;

/// The smallest `max_message_bytes` that carries a payload of `largest_cap` bytes with everything a message
/// carries beside it: the framing, a sealed payload's envelope, the names of an op, every bounded field, the
/// fixed fields of an invocation and the custom metadata `metadata` allows, with the framing of its entries.
#[must_use]
pub fn least_message_bytes(largest_cap: u64, metadata: &MetadataConfig) -> u64 {
    largest_cap
        .saturating_add(MESSAGE_FRAMING_BYTES)
        .saturating_add(SEALED_PAYLOAD_OVERHEAD_BYTES)
        .saturating_add(OP_NAMES_BYTES)
        .saturating_add(BOUNDED_FIELDS_BYTES)
        .saturating_add(INVOCATION_FIXED_FIELDS_BYTES)
        .saturating_add(metadata.max_total_bytes.bytes())
        .saturating_add(
            u64::from(metadata.max_entries).saturating_mul(METADATA_ENTRY_FRAMING_BYTES),
        )
}

fn check_message_limit(
    key: &str,
    listener: &ListenerConfig,
    config: &ClusterConfig,
    report: &mut Report,
) {
    let key = format!("{key}.max_message_bytes");
    let largest = listener.max_message_bytes.bytes();
    if largest == 0 {
        report.push(key, ViolationKind::NotPositive);
        return;
    }
    let least = least_message_bytes(
        config
            .caps
            .max_request_bytes
            .bytes()
            .max(config.caps.max_response_bytes.bytes()),
        &config.metadata,
    );
    if largest < least {
        report.push(key, ViolationKind::TooSmallForCaps { least });
    }
}

#[cfg(test)]
#[path = "listeners_test.rs"]
mod listeners_test;
