use super::{Report, ViolationKind};
use crate::is_never_logged;
use crate::{MetadataConfig, ObservabilityConfig};

pub(super) fn check_metadata(metadata: &MetadataConfig, report: &mut Report) {
    for (index, prefix) in metadata.allowed_prefixes.iter().enumerate() {
        let key = format!("metadata.allowed_prefixes[{index}]");
        if prefix.is_empty() {
            report.push(key, ViolationKind::Empty);
        } else if *prefix != prefix.to_lowercase() {
            report.push(key, ViolationKind::NotLowercase);
        }
    }
}

pub(super) fn check_observability(observability: &ObservabilityConfig, report: &mut Report) {
    check_never_logged_names(
        "observability.log_user_attributes",
        &observability.log_user_attributes,
        report,
    );
    check_never_logged_names(
        "observability.trace_user_attributes",
        &observability.trace_user_attributes,
        report,
    );
    if let Some(otlp) = &observability.otlp {
        report.http_url("observability.otlp.endpoint", &otlp.endpoint);
        if !(0.0..=1.0).contains(&otlp.sample_ratio) {
            report.push("observability.otlp.sample_ratio", ViolationKind::NotARatio);
        }
    }
}

/// Refuses a name the node never shows, which `key` lists as one it should.
fn check_never_logged_names(key: &str, names: &[String], report: &mut Report) {
    for (index, name) in names.iter().enumerate() {
        if is_never_logged(name) {
            report.push(format!("{key}[{index}]"), ViolationKind::NeverLogged);
        }
    }
}

#[cfg(test)]
#[path = "observability_test.rs"]
mod observability_test;
