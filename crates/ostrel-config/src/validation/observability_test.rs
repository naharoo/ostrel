use crate::test_support::{parse_section, valid_config, violation, violations};
use crate::{ClusterConfig, OtlpConfig, ViolationKind};

fn with_otlp(yaml: &str) -> ClusterConfig {
    let mut config = valid_config();
    config.observability.otlp = Some(parse_section::<OtlpConfig>(yaml));
    config
}

#[test]
fn accepts_valid_otlp_export() {
    for ratio in ["0", "0.1", "1"] {
        let config = with_otlp(&format!(
            "{{ endpoint: \"http://otel-collector:4317\", sample_ratio: {ratio} }}"
        ));
        assert_eq!(violations(&config), [], "{ratio}");
    }
}

#[test]
fn rejects_otlp_endpoint_that_is_not_an_http_url() {
    let config = with_otlp("endpoint: otel-collector:4317");
    assert_eq!(
        violations(&config),
        violation("observability.otlp.endpoint", ViolationKind::InvalidUrl)
    );
}

#[test]
fn rejects_sample_ratio_outside_zero_to_one() {
    for ratio in ["-0.1", "1.01", ".nan", ".inf"] {
        let config = with_otlp(&format!(
            "{{ endpoint: \"http://otel-collector:4317\", sample_ratio: {ratio} }}"
        ));
        assert_eq!(
            violations(&config),
            violation("observability.otlp.sample_ratio", ViolationKind::NotARatio),
            "{ratio}"
        );
    }
}

#[test]
fn rejects_empty_and_uppercase_metadata_prefixes() {
    let mut config = valid_config();
    config.metadata.allowed_prefixes = ["x-ostrel-meta-", "", "X-Acme-"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(
        violations(&config),
        [
            ("metadata.allowed_prefixes[1]", ViolationKind::Empty),
            ("metadata.allowed_prefixes[2]", ViolationKind::NotLowercase),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}
