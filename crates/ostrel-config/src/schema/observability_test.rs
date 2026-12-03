use std::path::PathBuf;

use super::*;
use crate::SecretRef;
use crate::test_support::{parse_section, section_error};

#[test]
fn observability_defaults_match_the_spec() {
    let observability: ObservabilityConfig = parse_section("{}");
    assert_eq!(
        observability,
        ObservabilityConfig {
            otlp: None,
            metrics: MetricsConfig {
                exemplars: false,
                group_label: true
            },
            logs: LogsConfig {
                include_tenant: true
            },
            trace_user_attributes: Vec::new(),
            log_user_attributes: Vec::new(),
        }
    );
}

#[test]
fn otlp_defaults_to_grpc_with_full_sampling() {
    let otlp: OtlpConfig = parse_section("endpoint: http://otel-collector:4317\n");
    assert_eq!(
        otlp,
        OtlpConfig {
            endpoint: "http://otel-collector:4317".to_owned(),
            protocol: OtlpProtocol::Grpc,
            headers: None,
            sample_ratio: 1.0,
        }
    );
}

#[test]
fn otlp_reads_protocol_headers_and_ratio() {
    let otlp: OtlpConfig = parse_section(
        "endpoint: http://o:4318\nprotocol: http\nheaders_file: /run/otlp\nsample_ratio: 0.1\n",
    );
    assert_eq!(otlp.protocol, OtlpProtocol::Http);
    assert_eq!(
        otlp.headers,
        Some(SecretRef::File(PathBuf::from("/run/otlp")))
    );
    assert!((otlp.sample_ratio - 0.1).abs() < f64::EPSILON);
}

#[test]
fn otlp_requires_endpoint() {
    let error = section_error::<OtlpConfig>("protocol: grpc\n");
    assert_eq!(error.message(), "missing field `endpoint`");
}

#[test]
fn inline_otlp_headers_are_rejected() {
    let error =
        section_error::<OtlpConfig>("endpoint: http://o\nheaders: \"authorization=Bearer abc\"\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `headers` must not hold a secret inline; reference it with `headers_env` or `headers_file`"
    );
    assert_eq!(
        error.to_string(),
        "invalid value: map, expected a valid secret reference: `headers` must not hold a secret inline; reference it with `headers_env` or `headers_file`"
    );
}

#[test]
fn unknown_otlp_protocol_is_rejected() {
    let error = section_error::<OtlpConfig>("endpoint: http://o\nprotocol: thrift\n");
    assert_eq!(
        error.message(),
        "invalid value: string \"thrift\", expected one of `grpc`, `http`"
    );
}

#[test]
fn user_attribute_lists_are_read() {
    let observability: ObservabilityConfig =
        parse_section("trace_user_attributes: [subject]\nlog_user_attributes: [subject, tenant]\n");
    assert_eq!(observability.trace_user_attributes, ["subject"]);
    assert_eq!(observability.log_user_attributes, ["subject", "tenant"]);
}

#[test]
fn otlp_protocols_are_named_as_in_config() {
    crate::test_support::assert_named(OtlpProtocol::ALL, OtlpProtocol::name, &["grpc", "http"]);
}
