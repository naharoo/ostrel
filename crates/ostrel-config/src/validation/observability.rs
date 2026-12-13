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
    for (index, name) in observability.log_user_attributes.iter().enumerate() {
        if is_never_logged(name) {
            report.push(
                format!("observability.log_user_attributes[{index}]"),
                ViolationKind::NeverLogged,
            );
        }
    }
    if let Some(otlp) = &observability.otlp {
        report.http_url("observability.otlp.endpoint", &otlp.endpoint);
        if !(0.0..=1.0).contains(&otlp.sample_ratio) {
            report.push("observability.otlp.sample_ratio", ViolationKind::NotARatio);
        }
    }
}

#[cfg(test)]
#[path = "observability_test.rs"]
mod observability_test;
