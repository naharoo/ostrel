use std::collections::BTreeMap;
use std::path::PathBuf;

use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{CelExpression, ConfigDuration, SecretRef};

#[test]
fn client_auth_defaults_match_the_spec() {
    let client: ClientAuthConfig =
        parse_section("issuer: https://ostrel\nsigning_keys_env: OSTREL_SIGNING_KEYS\n");
    assert_eq!(
        client,
        ClientAuthConfig {
            issuer: "https://ostrel".to_owned(),
            token_endpoint: None,
            audience: None,
            token_ttl: ConfigDuration::from_mins(15),
            token_rate_per_second: 20,
            token_burst: 40,
            signing_keys: SecretRef::Env("OSTREL_SIGNING_KEYS".to_owned()),
            federation: Vec::new(),
            clients: Vec::new(),
            clients_files: Vec::new(),
        }
    );
}

#[test]
fn audience_defaults_to_the_cluster_name() {
    let client: ClientAuthConfig = parse_section("issuer: i\nsigning_keys_env: K\n");
    assert_eq!(client.audience("prod-eu"), "prod-eu");
    let client: ClientAuthConfig =
        parse_section("issuer: i\nsigning_keys_env: K\naudience: ostrel-prod\n");
    assert_eq!(client.audience("prod-eu"), "ostrel-prod");
}

#[test]
fn token_endpoint_defaults_to_issuer_path() {
    let client: ClientAuthConfig =
        parse_section("issuer: https://ostrel.example\nsigning_keys_env: K\n");
    assert_eq!(
        client.token_endpoint(),
        "https://ostrel.example/oauth2/token"
    );
    let client: ClientAuthConfig = parse_section(
        "issuer: https://ostrel.example\nsigning_keys_env: K\ntoken_endpoint: https://edge.example/token\n",
    );
    assert_eq!(client.token_endpoint(), "https://edge.example/token");
}

#[test]
fn signing_keys_reference_is_required() {
    let error = section_error::<ClientAuthConfig>("issuer: i\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: one of `signing_keys_env` or `signing_keys_file` is required"
    );
}

#[test]
fn inline_signing_keys_are_rejected() {
    let error = section_error::<ClientAuthConfig>("issuer: i\nsigning_keys: '{\"keys\":[]}'\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `signing_keys` must not hold a secret inline; reference it with `signing_keys_env` or `signing_keys_file`"
    );
}

#[test]
fn signing_keys_with_both_env_and_file_are_rejected() {
    let error = section_error::<ClientAuthConfig>(
        "issuer: i\nsigning_keys_env: K\nsigning_keys_file: /k\n",
    );
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: set exactly one of `signing_keys_env` and `signing_keys_file`, not both"
    );
}

#[test]
fn client_auth_requires_issuer() {
    let error = section_error::<ClientAuthConfig>("signing_keys_env: K\n");
    assert_eq!(error.message(), "missing field `issuer`");
}

#[test]
fn federation_entry_is_read_with_its_defaults() {
    let entry: FederationEntry = parse_section(
        "\
name: k8s
issuer: https://kubernetes.default.svc.cluster.local
jwks_uri: https://kubernetes.default.svc/openid/v1/jwks
jwks_ca_file: /var/run/secrets/kubernetes.io/serviceaccount/ca.crt
jwks_bearer_token_file: /var/run/secrets/kubernetes.io/serviceaccount/token
audience: ostrel
condition: \"claims.sub.startsWith('system:serviceaccount:')\"
client_id: claims.sub
",
    );
    assert_eq!(
        entry,
        FederationEntry {
            name: "k8s".to_owned(),
            issuer: "https://kubernetes.default.svc.cluster.local".to_owned(),
            jwks_uri: Some("https://kubernetes.default.svc/openid/v1/jwks".to_owned()),
            jwks_ca_file: Some(PathBuf::from(
                "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt"
            )),
            jwks_bearer_token_file: Some(PathBuf::from(
                "/var/run/secrets/kubernetes.io/serviceaccount/token"
            )),
            audience: "ostrel".to_owned(),
            condition: Some(CelExpression::new(
                "claims.sub.startsWith('system:serviceaccount:')"
            )),
            client_id: CelExpression::new("claims.sub"),
            clock_skew: ConfigDuration::from_secs(30),
        }
    );
}

#[test]
fn federation_entry_requires_name_issuer_audience_and_client_id() {
    for (yaml, expected) in [
        (
            "issuer: i\naudience: a\nclient_id: c\n",
            "missing field `name`",
        ),
        (
            "name: n\naudience: a\nclient_id: c\n",
            "missing field `issuer`",
        ),
        (
            "name: n\nissuer: i\nclient_id: c\n",
            "missing field `audience`",
        ),
        (
            "name: n\nissuer: i\naudience: a\n",
            "missing field `client_id`",
        ),
    ] {
        let error = section_error::<FederationEntry>(yaml);
        assert_eq!(error.message(), expected);
    }
}

#[test]
fn client_entry_is_enabled_by_default() {
    let client: ClientEntry = parse_section("id: legacy-batch\n");
    assert_eq!(
        client,
        ClientEntry {
            id: "legacy-batch".to_owned(),
            enabled: true,
            labels: BTreeMap::new(),
            methods: ClientMethods::default()
        }
    );
}

#[test]
fn client_entry_reads_labels_and_federation_method() {
    let client: ClientEntry = parse_section(
        "id: \"system:serviceaccount:payments:billing-worker\"\nenabled: false\nlabels: { team: payments, tenant: acme }\nmethods:\n  federation: [k8s]\n",
    );
    assert!(!client.enabled);
    assert_eq!(
        client.labels.get("tenant").map(String::as_str),
        Some("acme")
    );
    assert_eq!(client.methods.federation, ["k8s"]);
}

#[test]
fn client_entry_requires_id() {
    let error = section_error::<ClientEntry>("enabled: true\n");
    assert_eq!(error.message(), "missing field `id`");
}

#[test]
fn client_secret_hash_may_be_inline() {
    let method: ClientSecretMethod =
        parse_section("hash: \"$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA\"\n");
    assert_eq!(
        method.hash,
        ClientSecretHash::Inline("$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA".to_owned())
    );
}

#[test]
fn client_secret_hash_may_be_referenced() {
    let from_env: ClientSecretMethod = parse_section("hash_env: H\n");
    let from_file: ClientSecretMethod = parse_section("hash_file: /h\n");
    assert_eq!(
        from_env.hash,
        ClientSecretHash::Reference(SecretRef::Env("H".to_owned()))
    );
    assert_eq!(
        from_file.hash,
        ClientSecretHash::Reference(SecretRef::File(PathBuf::from("/h")))
    );
}

#[test]
fn client_secret_hash_sources_are_exclusive() {
    for yaml in [
        "hash: h\nhash_env: H\n",
        "hash: h\nhash_file: /h\n",
        "hash_env: H\nhash_file: /h\n",
    ] {
        let error = section_error::<ClientSecretMethod>(yaml);
        assert_eq!(
            error.message(),
            "invalid value: map, expected a valid secret reference: set exactly one of `hash`, `hash_env` and `hash_file`"
        );
    }
}

#[test]
fn client_secret_hash_reference_must_not_be_empty() {
    for (yaml, expected) in [
        (
            "hash_env: \"\"\n",
            "invalid value: map, expected a valid secret reference: `hash_env` must name an environment variable",
        ),
        (
            "hash_file: \"\"\n",
            "invalid value: map, expected a valid secret reference: `hash_file` must name a file",
        ),
    ] {
        let error = section_error::<ClientSecretMethod>(yaml);
        assert_eq!(error.message(), expected);
    }
}

#[test]
fn client_secret_hash_is_required() {
    let error = section_error::<ClientSecretMethod>("{}");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: one of `hash`, `hash_env` or `hash_file` is required"
    );
}

#[test]
fn private_key_jwt_method_reads_jwks_uri() {
    let methods: ClientMethods =
        parse_section("private_key_jwt: { jwks_uri: https://partner.example.com/jwks.json }\n");
    assert_eq!(
        methods.private_key_jwt,
        Some(PrivateKeyJwtMethod::JwksUri(
            "https://partner.example.com/jwks.json".to_owned()
        ))
    );
}

#[test]
fn private_key_jwt_method_reads_an_inline_jwks() {
    let methods: ClientMethods = parse_section(
        "private_key_jwt:\n  jwks:\n    keys:\n      - { kty: OKP, crv: Ed25519, x: abc, kid: k1 }\n",
    );
    assert_eq!(
        methods.private_key_jwt,
        Some(PrivateKeyJwtMethod::Jwks(serde_json::json!({
            "keys": [{"kty": "OKP", "crv": "Ed25519", "x": "abc", "kid": "k1"}]
        })))
    );
}

#[test]
fn private_key_jwt_method_refuses_both_an_inline_jwks_and_a_jwks_uri() {
    let error = section_error::<PrivateKeyJwtMethod>(
        "{ jwks: { keys: [] }, jwks_uri: https://partner.example.com/jwks.json }",
    );
    assert_eq!(
        error.message(),
        "invalid value: map, expected exactly one of `jwks` or `jwks_uri`"
    );
}

#[test]
fn private_key_jwt_method_refuses_neither_an_inline_jwks_nor_a_jwks_uri() {
    let error = section_error::<PrivateKeyJwtMethod>("{}");
    assert_eq!(
        error.message(),
        "invalid value: map, expected exactly one of `jwks` or `jwks_uri`"
    );
}

#[test]
fn private_key_jwt_method_refuses_unknown_keys() {
    let error = section_error::<PrivateKeyJwtMethod>("{ jwks_uri: https://p/jwks, bogus: 1 }");
    assert_eq!(
        error.message(),
        "unknown field `bogus`, expected one of jwks, jwks_uri"
    );
}

#[test]
fn private_key_jwt_method_serializes_the_one_key_it_was_given() {
    let uri = PrivateKeyJwtMethod::JwksUri("https://p/jwks".to_owned());
    assert_eq!(
        serde_json::to_value(&uri).unwrap(),
        serde_json::json!({"jwks_uri": "https://p/jwks"})
    );
    let inline = PrivateKeyJwtMethod::Jwks(serde_json::json!({"keys": []}));
    assert_eq!(
        serde_json::to_value(&inline).unwrap(),
        serde_json::json!({"jwks": {"keys": []}})
    );
}

#[test]
fn client_registry_file_is_a_list_of_clients() {
    let clients = parse_client_registry("- id: a\n- id: b\n  labels: { team: data }\n").unwrap();
    assert_eq!(
        clients.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
}

#[test]
fn client_registry_file_rejects_unknown_keys() {
    let error = parse_client_registry("- id: a\n  bogus: 1\n").unwrap_err();
    assert_eq!(
        error.message(),
        "unknown field `bogus`, expected one of id, enabled, labels, methods"
    );
    assert_eq!(
        error.location(),
        Some(crate::Location { line: 2, column: 3 })
    );
}

#[test]
fn secret_reference_error_points_at_its_mapping() {
    let error = crate::ClusterConfig::from_yaml(&format!(
        "{}auth:\n  client:\n    issuer: i\n    signing_keys_env: K\n    clients:\n      - id: a\n      - id: b\n        methods:\n          client_secret: {{ hash: h, hash_env: H }}\n",
        crate::test_support::MINIMAL_CONFIG
    ))
    .unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: set exactly one of `hash`, `hash_env` and `hash_file`"
    );
    assert_eq!(
        error.location(),
        Some(crate::Location {
            line: 17,
            column: 11
        })
    );
}

#[test]
fn the_limits_of_the_token_endpoint_are_read_from_their_keys() {
    let client: ClientAuthConfig = parse_section(
        "issuer: i\nsigning_keys_env: K\ntoken_rate_per_second: 5\ntoken_burst: 12\n",
    );
    assert_eq!((client.token_rate_per_second, client.token_burst), (5, 12));
}

#[test]
fn a_limit_of_the_token_endpoint_that_is_not_a_count_of_u32_is_refused() {
    let messages = [
        "token_rate_per_second: -1",
        "token_rate_per_second: 4294967296",
        "token_burst: -1",
        "token_burst: 4294967296",
        "token_burst: 1.5",
    ]
    .map(|line| {
        section_error::<ClientAuthConfig>(&format!("issuer: i\nsigning_keys_env: K\n{line}\n"))
            .message()
            .to_owned()
    });
    assert_eq!(
        messages,
        [
            "invalid u32",
            "invalid u32",
            "invalid u32",
            "invalid u32",
            "invalid u32",
        ]
    );
}
