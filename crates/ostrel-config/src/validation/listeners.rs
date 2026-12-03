use std::net::IpAddr;

use super::{Condition, Report, UniqueNames, ViolationKind};
use crate::{ClusterConfig, HostPort, HttpListenerConfig, ListenerConfig, ListenerKind};

pub(super) fn check_listeners(config: &ClusterConfig, report: &mut Report) {
    if config.listeners.is_empty() {
        report.push("listeners", ViolationKind::Empty);
    }
    let mut names = UniqueNames::default();
    for (index, listener) in config.listeners.iter().enumerate() {
        let key = format!("listeners[{index}]");
        names.check(report, format!("{key}.name"), &listener.name);
        check_listener(&key, listener, report);
    }
    check_bind_conflicts(config, report);
}

fn check_listener(key: &str, listener: &ListenerConfig, report: &mut Report) {
    if listener.expose.is_empty() {
        report.push(format!("{key}.expose"), ViolationKind::Empty);
    }
    for (index, label) in listener.expose.iter().enumerate() {
        report.non_empty(format!("{key}.expose[{index}]"), label);
    }
    report.positive(format!("{key}.max_connections"), listener.max_connections);
    report.positive(
        format!("{key}.max_concurrent_streams_per_connection"),
        listener.max_concurrent_streams_per_connection,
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
    for (index, cidr) in http.trusted_proxies.iter().enumerate() {
        if !is_cidr(cidr) {
            report.push(
                format!("{key}.trusted_proxies[{index}]"),
                ViolationKind::InvalidCidr,
            );
        }
    }
    if let Some(cors) = &http.cors
        && cors.allowed_origins.is_empty()
    {
        report.push(format!("{key}.cors.allowed_origins"), ViolationKind::Empty);
    }
}

fn is_cidr(value: &str) -> bool {
    let Some((address, prefix_length)) = value.split_once('/') else {
        return false;
    };
    let Ok(address) = address.parse::<IpAddr>() else {
        return false;
    };
    let max_prefix_length = match address {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    !prefix_length.is_empty()
        && prefix_length.bytes().all(|byte| byte.is_ascii_digit())
        && prefix_length
            .parse::<u8>()
            .is_ok_and(|length| length <= max_prefix_length)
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

#[cfg(test)]
#[path = "listeners_test.rs"]
mod listeners_test;
