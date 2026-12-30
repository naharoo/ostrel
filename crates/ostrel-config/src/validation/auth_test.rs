use crate::test_support::{parse_section, valid_config, violation, violations};
use crate::{AuthConfig, ClusterConfig, ViolationKind, token_limit_violations};

fn with_auth(yaml: &str) -> ClusterConfig {
    let mut config = valid_config();
    let client = config.auth.client.take();
    config.auth = parse_section::<AuthConfig>(yaml);
    config.auth.client = config.auth.client.or(client);
    config.control.ui.enabled = false;
    config
}

fn duplicate_of(first_key: &str) -> ViolationKind {
    ViolationKind::Duplicate {
        first_key: first_key.to_owned(),
    }
}

const CLIENT_AUTH: &str = "\
client:
  issuer: https://ostrel.example.com
  signing_keys_env: OSTREL_SIGNING_KEYS
";

#[test]
fn accepts_consistent_auth_sections() {
    let config = with_auth(&format!(
        "{CLIENT_AUTH}  federation:
    - {{ name: k8s, issuer: https://k8s, audience: ostrel, client_id: claims.sub }}
  clients:
    - {{ id: billing, methods: {{ federation: [k8s] }} }}
    - {{ id: reports }}
user:
  issuers:
    - {{ name: keycloak, issuer: https://kc, audiences: [ostrel] }}
control:
  issuers:
    - {{ name: corp, issuer: https://login, audiences: [ostrel-control] }}
  ui: {{ issuer: corp, client_id: ostrel-ui }}
  cli: {{ issuer: corp, client_id: ostrel-cli }}
"
    ));
    assert_eq!(violations(&config), []);
}

#[test]
fn rejects_empty_and_duplicate_federation_names() {
    let config = with_auth(&format!(
        "{CLIENT_AUTH}  federation:
    - {{ name: k8s, issuer: https://a, audience: ostrel, client_id: claims.sub }}
    - {{ name: \"\", issuer: https://b, audience: ostrel, client_id: claims.sub }}
    - {{ name: k8s, issuer: https://c, audience: ostrel, client_id: claims.sub }}
"
    ));
    assert_eq!(
        violations(&config),
        [
            ("auth.client.federation[1].name", ViolationKind::Empty),
            (
                "auth.client.federation[2].name",
                duplicate_of("auth.client.federation[0].name")
            ),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn rejects_empty_and_duplicate_client_ids() {
    let config = with_auth(&format!(
        "{CLIENT_AUTH}  clients:
    - {{ id: billing }}
    - {{ id: \"\" }}
    - {{ id: billing }}
"
    ));
    assert_eq!(
        violations(&config),
        [
            ("auth.client.clients[1].id", ViolationKind::Empty),
            (
                "auth.client.clients[2].id",
                duplicate_of("auth.client.clients[0].id")
            ),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn rejects_client_federation_method_naming_no_federation_entry() {
    let config = with_auth(&format!(
        "{CLIENT_AUTH}  clients:
    - {{ id: billing, methods: {{ federation: [k8s] }} }}
"
    ));
    assert_eq!(
        violations(&config),
        violation(
            "auth.client.clients[0].methods.federation[0]",
            ViolationKind::UnknownReference {
                name: "k8s".to_owned(),
                target: "auth.client.federation",
            }
        )
    );
}

#[test]
fn rejects_duplicate_user_and_control_issuer_names() {
    let config = with_auth(
        "\
user:
  issuers:
    - { name: kc, issuer: https://a, audiences: [ostrel] }
    - { name: kc, issuer: https://b, audiences: [ostrel] }
control:
  issuers:
    - { name: \"\", issuer: https://c, audiences: [ostrel] }
",
    );
    assert_eq!(
        violations(&config),
        [
            (
                "auth.user.issuers[1].name",
                duplicate_of("auth.user.issuers[0].name")
            ),
            ("auth.control.issuers[0].name", ViolationKind::Empty),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn rejects_ui_and_cli_logins_naming_no_control_issuer() {
    let config = with_auth(
        "\
control:
  issuers:
    - { name: corp, issuer: https://login, audiences: [ostrel-control] }
  ui: { issuer: github, client_id: ostrel-ui }
  cli: { issuer: okta, client_id: ostrel-cli }
",
    );
    assert_eq!(
        violations(&config),
        [
            (
                "auth.control.ui.issuer",
                ViolationKind::UnknownReference {
                    name: "github".to_owned(),
                    target: "auth.control.issuers",
                }
            ),
            (
                "auth.control.cli.issuer",
                ViolationKind::UnknownReference {
                    name: "okta".to_owned(),
                    target: "auth.control.issuers",
                }
            ),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

fn with_token_limits(rate: u32, burst: u32) -> ClusterConfig {
    with_auth(&format!(
        "{CLIENT_AUTH}  token_rate_per_second: {rate}\n  token_burst: {burst}\n"
    ))
}

#[test]
fn rejects_a_token_endpoint_limit_of_zero() {
    assert_eq!(
        violations(&with_token_limits(0, 0)),
        [
            (
                "auth.client.token_rate_per_second",
                ViolationKind::NotPositive
            ),
            ("auth.client.token_burst", ViolationKind::NotPositive),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn rejects_a_token_endpoint_rate_a_node_cannot_space_by_a_microsecond() {
    assert_eq!(
        violations(&with_token_limits(1_000_001, 1)),
        violation(
            "auth.client.token_rate_per_second",
            ViolationKind::TooLarge { limit: 1_000_000 }
        )
    );
}

#[test]
fn accepts_the_smallest_and_the_largest_token_endpoint_limits() {
    assert_eq!(violations(&with_token_limits(1, 1)), []);
    assert_eq!(violations(&with_token_limits(1, 60)), []);
    assert_eq!(violations(&with_token_limits(1_000_000, 10_000)), []);
}

#[test]
fn rejects_a_token_burst_of_more_than_a_minute_of_the_rate() {
    for (rate, burst, ceiling) in [(1, 61, 60), (100, 6_001, 6_000), (166, 9_961, 9_960)] {
        assert_eq!(
            violations(&with_token_limits(rate, burst)),
            violation(
                "auth.client.token_burst",
                ViolationKind::TooLarge { limit: ceiling }
            ),
            "rate {rate} burst {burst}"
        );
    }
}

#[test]
fn rejects_a_token_burst_over_ten_thousand_whatever_the_rate() {
    for rate in [167, 1_000_000] {
        assert_eq!(
            violations(&with_token_limits(rate, 10_001)),
            violation(
                "auth.client.token_burst",
                ViolationKind::TooLarge { limit: 10_000 }
            ),
            "rate {rate}"
        );
    }
    assert_eq!(
        violations(&with_token_limits(1_000_000, u32::MAX)),
        violation(
            "auth.client.token_burst",
            ViolationKind::TooLarge { limit: 10_000 }
        )
    );
}

#[test]
fn a_rate_over_the_ceiling_and_a_burst_over_its_ceiling_are_both_reported() {
    assert_eq!(
        violations(&with_token_limits(1_000_001, 10_001)),
        [
            (
                "auth.client.token_rate_per_second",
                ViolationKind::TooLarge { limit: 1_000_000 }
            ),
            (
                "auth.client.token_burst",
                ViolationKind::TooLarge { limit: 10_000 }
            ),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn a_zero_rate_reports_the_rate_and_judges_the_burst_by_the_ceiling_alone() {
    assert_eq!(
        violations(&with_token_limits(0, 10_001)),
        [
            (
                "auth.client.token_rate_per_second",
                ViolationKind::NotPositive
            ),
            (
                "auth.client.token_burst",
                ViolationKind::TooLarge { limit: 10_000 }
            ),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn the_shared_rule_reports_what_validation_reports() {
    let reported = token_limit_violations(1_000_001, 0)
        .iter()
        .map(|violation| (violation.key().to_owned(), violation.kind().clone()))
        .collect::<Vec<_>>();

    assert_eq!(
        reported,
        [
            (
                "auth.client.token_rate_per_second",
                ViolationKind::TooLarge { limit: 1_000_000 }
            ),
            ("auth.client.token_burst", ViolationKind::NotPositive),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
    assert_eq!(token_limit_violations(20, 40), []);
}

#[test]
fn the_message_of_a_rate_over_the_ceiling_names_the_ceiling() {
    assert_eq!(
        ViolationKind::TooLarge { limit: 1_000_000 }.to_string(),
        "must be at most 1000000"
    );
}

#[test]
fn rejects_a_client_id_that_begins_with_the_prefix_naming_an_operator() {
    let config = with_auth(&format!(
        "{CLIENT_AUTH}  clients:
    - {{ id: billing }}
    - {{ id: \"control:olga\" }}
"
    ));
    assert_eq!(
        violations(&config),
        violation(
            "auth.client.clients[1].id",
            ViolationKind::ReservedPrefix { prefix: "control:" }
        )
    );
}

#[test]
fn an_empty_audience_of_the_cli_login_is_refused_naming_the_key() {
    let config = with_auth(
        "control:\n  issuers:\n    - name: corp\n      issuer: https://login.acme.com\n      audiences: [ostrel-control]\n  cli:\n    issuer: corp\n    client_id: ostrel-cli\n    audience: \"\"\n",
    );

    assert_eq!(
        violations(&config),
        [("auth.control.cli.audience", ViolationKind::Empty)]
            .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn the_verified_token_cache_holds_a_million_tokens_at_most() {
    let at_the_ceiling = with_auth(&format!(
        "{CLIENT_AUTH}token_cache: {{ capacity: 1000000 }}\n"
    ));
    let beyond = with_auth(&format!(
        "{CLIENT_AUTH}token_cache: {{ capacity: 1000001 }}\n"
    ));

    assert_eq!(
        (violations(&at_the_ceiling), violations(&beyond)),
        (
            vec![],
            violation(
                "auth.token_cache.capacity",
                ViolationKind::TooLarge { limit: 1_000_000 }
            )
        )
    );
}
