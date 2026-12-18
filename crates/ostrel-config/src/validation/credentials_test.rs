use crate::test_support::{MINIMAL_CONFIG, violation, violations};
use crate::{ClusterConfig, ViolationKind};

const URL_KEYS: [&str; 13] = [
    "control.public_url",
    "observability.otlp.endpoint",
    "auth.client.issuer",
    "auth.client.token_endpoint",
    "auth.client.federation[0].issuer",
    "auth.client.federation[0].jwks_uri",
    "auth.client.clients[0].methods.private_key_jwt.jwks_uri",
    "auth.user.issuers[0].issuer",
    "auth.user.issuers[0].jwks_uri",
    "auth.control.issuers[0].issuer",
    "auth.control.issuers[0].jwks_uri",
    "auth.control.issuers[1].issuer",
    "auth.control.issuers[1].jwks_uri",
];

fn host(index: usize) -> String {
    format!("host-{index}.example.com")
}

fn config_with(url: impl Fn(usize) -> String) -> ClusterConfig {
    let yaml = format!(
        "{MINIMAL_CONFIG}\
control:
  public_url: {u0}
observability:
  otlp:
    endpoint: {u1}
auth:
  client:
    issuer: {u2}
    token_endpoint: {u3}
    signing_keys_env: OSTREL_SIGNING_KEYS
    federation:
      - {{ name: k8s, issuer: {u4}, jwks_uri: {u5}, audience: ostrel, client_id: claims.sub }}
    clients:
      - {{ id: signer, methods: {{ private_key_jwt: {{ jwks_uri: {u6} }} }} }}
  user:
    issuers:
      - {{ name: keycloak, issuer: {u7}, jwks_uri: {u8}, audiences: [ostrel] }}
  control:
    issuers:
      - {{ name: corp, issuer: {u9}, jwks_uri: {u10}, audiences: [ostrel] }}
      - {{ name: other, issuer: {u11}, jwks_uri: {u12}, audiences: [ostrel] }}
",
        u0 = url(0),
        u1 = url(1),
        u2 = url(2),
        u3 = url(3),
        u4 = url(4),
        u5 = url(5),
        u6 = url(6),
        u7 = url(7),
        u8 = url(8),
        u9 = url(9),
        u10 = url(10),
        u11 = url(11),
        u12 = url(12),
    );
    let mut config = ClusterConfig::from_yaml(&yaml).unwrap();
    config.control.ui.enabled = false;
    config
}

#[test]
fn urls_without_credentials_are_accepted_even_with_an_at_sign_after_the_authority() {
    let config = config_with(|index| format!("https://{}/path@segment?q=a@b#f@g", host(index)));
    assert_eq!(violations(&config), []);
}

#[test]
fn every_url_field_refuses_credentials_and_names_its_key() {
    for (position, key) in URL_KEYS.iter().enumerate() {
        for userinfo in ["user:pass@", "user@", ":pass@"] {
            let config = config_with(|index| {
                if index == position {
                    format!("https://{userinfo}{}", host(index))
                } else {
                    format!("https://{}", host(index))
                }
            });
            assert_eq!(
                violations(&config),
                violation(key, ViolationKind::CarriesCredentials),
                "{key} with {userinfo}"
            );
        }
    }
}

#[test]
fn the_refusal_says_where_a_secret_goes() {
    assert_eq!(
        ViolationKind::CarriesCredentials.to_string(),
        "must not carry credentials (`user:password@`): a secret is read from an `_env` or `_file` key, and a URL that is not one is shown in the effective config"
    );
}
