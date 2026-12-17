use std::collections::BTreeMap;
use std::path::PathBuf;

use ostrel_config::{
    ClientSecretHash, ClientSecretMethod, PrivateKeyJwtMethod, SecretRef, SecretResolutionError,
};

use super::*;
use crate::cel::ClientIdentity;
use crate::client::{ClientSecret, ClientSecretHashError, RegistryFilesError};
use crate::jwt::JwkError;
use crate::test_support::{
    FakeRegistryFiles, FakeSecrets, TestKey, cheap_hash, client, client_auth_config,
    federated_client, private_key_client, private_key_uri_client, secret_client,
};

fn load(clients: Vec<ClientEntry>) -> Result<ClientRegistry, ClientRegistryError> {
    load_with_secrets(clients, &FakeSecrets::default())
}

fn load_with_secrets(
    clients: Vec<ClientEntry>,
    secrets: &FakeSecrets,
) -> Result<ClientRegistry, ClientRegistryError> {
    let files = FakeRegistryFiles::default();
    secrets.as_source(|secrets| {
        ClientRegistry::load(
            &client_auth_config(clients),
            |pattern| files.expand(pattern),
            |path| files.read(path),
            secrets,
        )
    })
}

fn with_files(patterns: &[(&str, &[&str])], files: &[(&str, &str)]) -> FakeRegistryFiles {
    FakeRegistryFiles {
        patterns: patterns
            .iter()
            .map(|(pattern, paths)| {
                (
                    (*pattern).to_owned(),
                    paths.iter().map(PathBuf::from).collect(),
                )
            })
            .collect(),
        files: files
            .iter()
            .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
            .collect(),
    }
}

fn load_with_files(
    inline: Vec<ClientEntry>,
    patterns: &[&str],
    files: &FakeRegistryFiles,
) -> Result<ClientRegistry, ClientRegistryError> {
    let mut config = client_auth_config(inline);
    config.clients_files = patterns
        .iter()
        .map(|pattern| (*pattern).to_owned())
        .collect();
    FakeSecrets::default().as_source(|secrets| {
        ClientRegistry::load(
            &config,
            |pattern| files.expand(pattern),
            |path| files.read(path),
            secrets,
        )
    })
}

fn secret(text: &str) -> ClientSecret {
    ClientSecret::new(text.to_owned())
}

#[test]
fn load_registers_the_inline_clients_with_their_labels() {
    let mut worker = client("billing-worker");
    worker.labels = BTreeMap::from([("team".to_owned(), "payments".to_owned())]);
    let registry = load(vec![worker, client("legacy-batch")]).unwrap();
    let registered = registry.get("billing-worker").unwrap();
    assert_eq!(registered.id(), "billing-worker");
    assert!(registered.is_enabled());
    assert_eq!(
        registered.identity(),
        ClientIdentity {
            id: "billing-worker".to_owned(),
            labels: BTreeMap::from([("team".to_owned(), "payments".to_owned())]),
        }
    );
    assert_eq!(
        registry.get("legacy-batch").map(RegisteredClient::id),
        Some("legacy-batch")
    );
    assert!(registry.get("nobody").is_none());
}

#[test]
fn load_adds_the_clients_of_every_file_each_pattern_matches() {
    let files = with_files(
        &[(
            "/etc/ostrel/clients/*.yaml",
            &["/etc/ostrel/clients/a.yaml", "/etc/ostrel/clients/b.yaml"],
        )],
        &[
            ("/etc/ostrel/clients/a.yaml", "- id: from-a\n"),
            (
                "/etc/ostrel/clients/b.yaml",
                "- id: from-b\n  enabled: false\n",
            ),
        ],
    );
    let registry = load_with_files(
        vec![client("inline")],
        &["/etc/ostrel/clients/*.yaml"],
        &files,
    )
    .unwrap();
    assert_eq!(
        registry.get("inline").map(RegisteredClient::id),
        Some("inline")
    );
    assert_eq!(
        registry.get("from-a").map(RegisteredClient::id),
        Some("from-a")
    );
    assert!(!registry.get("from-b").unwrap().is_enabled());
}

#[test]
fn load_reads_a_file_matched_by_two_patterns_once() {
    let files = with_files(
        &[("/c/*.yaml", &["/c/a.yaml"]), ("/c/a.*", &["/c/a.yaml"])],
        &[("/c/a.yaml", "- id: from-a\n")],
    );
    let registry = load_with_files(Vec::new(), &["/c/*.yaml", "/c/a.*"], &files).unwrap();
    assert_eq!(
        registry.get("from-a").map(RegisteredClient::id),
        Some("from-a")
    );
}

#[test]
fn load_accepts_a_pattern_that_matches_no_file() {
    let files = with_files(&[("/c/*.yaml", &[])], &[]);
    let registry = load_with_files(vec![client("inline")], &["/c/*.yaml"], &files).unwrap();
    assert_eq!(
        registry.get("inline").map(RegisteredClient::id),
        Some("inline")
    );
}

#[test]
fn load_rejects_an_invalid_pattern() {
    assert_eq!(
        load_with_files(Vec::new(), &["/c/[.yaml"], &FakeRegistryFiles::default()).unwrap_err(),
        ClientRegistryError::Files(RegistryFilesError::InvalidPattern {
            pattern: "/c/[.yaml".to_owned(),
            position: 0,
            reason: "unknown to the fake"
        })
    );
}

#[test]
fn load_rejects_an_unreadable_file() {
    let files = with_files(&[("/c/*.yaml", &["/c/gone.yaml"])], &[]);
    assert_eq!(
        load_with_files(Vec::new(), &["/c/*.yaml"], &files).unwrap_err(),
        ClientRegistryError::FileUnreadable {
            path: PathBuf::from("/c/gone.yaml"),
            kind: io::ErrorKind::NotFound
        }
    );
}

#[test]
fn load_rejects_a_file_that_is_not_a_client_list() {
    let files = with_files(
        &[("/c/*.yaml", &["/c/bad.yaml"])],
        &[("/c/bad.yaml", "clients:\n  - id: a\n")],
    );
    assert_eq!(
        load_with_files(Vec::new(), &["/c/*.yaml"], &files).unwrap_err(),
        ClientRegistryError::FileInvalid {
            path: PathBuf::from("/c/bad.yaml"),
            source: parse_client_registry("clients:\n  - id: a\n").unwrap_err()
        }
    );
}

#[test]
fn load_rejects_a_client_id_registered_twice_across_files() {
    let files = with_files(
        &[("/c/*.yaml", &["/c/a.yaml"])],
        &[("/c/a.yaml", "- id: billing-worker\n")],
    );
    assert_eq!(
        load_with_files(vec![client("billing-worker")], &["/c/*.yaml"], &files).unwrap_err(),
        ClientRegistryError::DuplicateClient {
            client_id: "billing-worker".to_owned()
        }
    );
}

#[test]
fn load_rejects_a_file_client_that_begins_with_the_operator_prefix_naming_file_and_id() {
    let files = with_files(
        &[("/c/*.yaml", &["/c/a.yaml"])],
        &[("/c/a.yaml", "- id: control:olga\n")],
    );
    let error = load_with_files(Vec::new(), &["/c/*.yaml"], &files).unwrap_err();
    assert_eq!(
        error,
        ClientRegistryError::ReservedClientIdInFile {
            path: PathBuf::from("/c/a.yaml"),
            client_id: "control:olga".to_owned(),
            prefix: "control:",
        }
    );
    assert_eq!(
        error.to_string(),
        "client `control:olga` in `/c/a.yaml` begins with `control:`, which names an operator of the control plane"
    );
}

#[test]
fn load_rejects_an_inline_client_that_begins_with_the_operator_prefix() {
    let error = load(vec![client("control:olga")]).unwrap_err();
    assert_eq!(
        error,
        ClientRegistryError::ReservedClientId {
            client_id: "control:olga".to_owned(),
            prefix: "control:",
        }
    );
    assert_eq!(
        error.to_string(),
        "client `control:olga` begins with `control:`, which names an operator of the control plane"
    );
}

#[test]
fn load_accepts_clients_that_merely_contain_the_operator_prefix() {
    let files = with_files(
        &[("/c/*.yaml", &["/c/a.yaml"])],
        &[("/c/a.yaml", "- id: x-control:b\n")],
    );
    let registry = load_with_files(vec![client("a-control:")], &["/c/*.yaml"], &files).unwrap();
    assert_eq!(
        registry
            .summaries()
            .into_iter()
            .map(|summary| summary.id)
            .collect::<Vec<_>>(),
        vec!["a-control:".to_owned(), "x-control:b".to_owned()]
    );
}

#[test]
fn load_rejects_an_empty_client_id() {
    assert_eq!(
        load(vec![client("")]).unwrap_err(),
        ClientRegistryError::EmptyClientId
    );
}

#[test]
fn load_rejects_a_file_client_naming_an_unknown_federation_entry() {
    let files = with_files(
        &[("/c/*.yaml", &["/c/a.yaml"])],
        &[(
            "/c/a.yaml",
            "- id: a\n  methods:\n    federation: [github]\n",
        )],
    );
    assert_eq!(
        load_with_files(Vec::new(), &["/c/*.yaml"], &files).unwrap_err(),
        ClientRegistryError::UnknownFederationEntry {
            client_id: "a".to_owned(),
            entry: "github".to_owned()
        }
    );
}

#[test]
fn load_accepts_a_private_key_jwt_client_with_an_inline_jwks() {
    let registry = load(vec![private_key_client(
        "partner-gateway",
        &TestKey::es256(),
    )])
    .unwrap();
    let partner = registry.enabled_client("partner-gateway").unwrap();
    assert_eq!(partner.id(), "partner-gateway");
    assert_eq!(
        registry.private_key_client("partner-gateway").unwrap().id(),
        "partner-gateway"
    );
}

#[test]
fn load_accepts_a_private_key_jwt_client_with_an_https_jwks_uri() {
    let partner =
        private_key_uri_client("partner-gateway", "https://partner.example.com/jwks.json");
    let registry = load(vec![partner]).unwrap();
    assert_eq!(
        registry.private_key_client("partner-gateway").unwrap().id(),
        "partner-gateway"
    );
}

#[test]
fn the_jwks_uris_are_those_of_the_private_key_jwt_clients_that_registered_one() {
    let registry = load(vec![
        private_key_uri_client("beta", "https://beta.example.com/jwks.json"),
        private_key_client("inline", &TestKey::ed25519(1)),
        secret_client("legacy", "s3cr3t"),
        private_key_uri_client("alpha", "https://alpha.example.com/jwks.json"),
    ])
    .unwrap();

    assert_eq!(
        registry.private_key_jwks_uris().collect::<Vec<_>>(),
        [
            "https://alpha.example.com/jwks.json",
            "https://beta.example.com/jwks.json"
        ]
    );
}

#[test]
fn load_rejects_a_jwks_uri_that_is_not_https() {
    let partner = private_key_uri_client("partner-gateway", "http://partner.example.com/jwks.json");
    assert_eq!(
        load(vec![partner]).unwrap_err(),
        ClientRegistryError::JwksUriNotHttps {
            client_id: "partner-gateway".to_owned(),
            jwks_uri: "http://partner.example.com/jwks.json".to_owned(),
        }
    );
}

#[test]
fn load_rejects_a_jwks_uri_that_is_not_a_url() {
    let partner = private_key_uri_client("partner-gateway", "partner.example.com/jwks.json");
    assert_eq!(
        load(vec![partner]).unwrap_err(),
        ClientRegistryError::JwksUriNotHttps {
            client_id: "partner-gateway".to_owned(),
            jwks_uri: "partner.example.com/jwks.json".to_owned(),
        }
    );
}

#[test]
fn load_rejects_an_inline_jwks_that_is_not_a_key_set() {
    let mut partner = client("partner-gateway");
    partner.methods.private_key_jwt = Some(PrivateKeyJwtMethod::Jwks(serde_json::json!({"k": 1})));
    assert_eq!(
        load(vec![partner]).unwrap_err(),
        ClientRegistryError::JwksInvalid {
            client_id: "partner-gateway".to_owned(),
            source: JwkError::NotAJwksDocument,
        }
    );
}

#[test]
fn load_rejects_an_inline_jwks_with_no_key_to_verify_with() {
    let mut partner = client("partner-gateway");
    partner.methods.private_key_jwt =
        Some(PrivateKeyJwtMethod::Jwks(serde_json::json!({"keys": []})));
    assert_eq!(
        load(vec![partner]).unwrap_err(),
        ClientRegistryError::JwksEmpty {
            client_id: "partner-gateway".to_owned(),
        }
    );
}

#[test]
fn private_key_client_refuses_a_client_that_has_only_a_secret() {
    let registry = load(vec![secret_client("legacy-batch", "s3cr3t")]).unwrap();
    assert_eq!(
        registry.private_key_client("legacy-batch").unwrap_err(),
        ClientLookupError::MethodNotAllowed {
            client_id: "legacy-batch".to_owned(),
            method: ClientAuthMethod::PrivateKeyJwt,
        }
    );
}

#[test]
fn private_key_client_refuses_an_unknown_and_a_disabled_client() {
    let mut retired = private_key_client("retired", &TestKey::es256());
    retired.enabled = false;
    let registry = load(vec![retired]).unwrap();
    assert_eq!(
        registry.private_key_client("nobody").unwrap_err(),
        ClientLookupError::UnknownClient {
            client_id: "nobody".to_owned()
        }
    );
    assert_eq!(
        registry.private_key_client("retired").unwrap_err(),
        ClientLookupError::ClientDisabled {
            client_id: "retired".to_owned()
        }
    );
}

#[test]
fn a_private_key_jwt_client_is_summarised_by_the_method_name_alone() {
    let registry = load(vec![private_key_client(
        "partner-gateway",
        &TestKey::es256(),
    )])
    .unwrap();
    let summaries = registry.summaries();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].methods, vec![ClientAuthMethod::PrivateKeyJwt]);
    assert!(!format!("{summaries:?}").contains("pk-1"));
}

fn referenced_hash_client(reference: SecretRef) -> ClientEntry {
    let mut entry = client("legacy-batch");
    entry.methods.client_secret = Some(ClientSecretMethod {
        hash: ClientSecretHash::Reference(reference),
    });
    entry
}

#[test]
fn load_resolves_a_hash_reference_and_trims_surrounding_whitespace() {
    let secrets = FakeSecrets {
        env: BTreeMap::new(),
        files: BTreeMap::from([(
            PathBuf::from("/run/hash"),
            format!("{}\n", cheap_hash("s3cr3t")).into_bytes(),
        )]),
    };
    let registry = load_with_secrets(
        vec![referenced_hash_client(SecretRef::File("/run/hash".into()))],
        &secrets,
    )
    .unwrap();
    assert_eq!(
        registry
            .authenticate_with_secret("legacy-batch", &secret("s3cr3t"))
            .map(RegisteredClient::id),
        Ok("legacy-batch")
    );
}

#[test]
fn load_rejects_a_hash_reference_that_does_not_resolve() {
    assert_eq!(
        load(vec![referenced_hash_client(SecretRef::Env(
            "LEGACY_HASH".to_owned(),
        ))])
        .unwrap_err(),
        ClientRegistryError::HashUnresolvable {
            client_id: "legacy-batch".to_owned(),
            source: SecretResolutionError::EnvVarNotSet {
                var: "LEGACY_HASH".to_owned()
            }
        }
    );
}

#[test]
fn load_rejects_a_resolved_hash_that_is_not_utf8() {
    let secrets = FakeSecrets {
        env: BTreeMap::new(),
        files: BTreeMap::from([(PathBuf::from("/run/hash"), vec![0xff, 0xfe])]),
    };
    assert_eq!(
        load_with_secrets(
            vec![referenced_hash_client(SecretRef::File("/run/hash".into()))],
            &secrets,
        )
        .unwrap_err(),
        ClientRegistryError::HashInvalid {
            client_id: "legacy-batch".to_owned(),
            source: ClientSecretHashError::Malformed
        }
    );
}

#[test]
fn load_rejects_a_hash_that_is_not_argon2id() {
    let mut entry = client("legacy-batch");
    entry.methods.client_secret = Some(ClientSecretMethod {
        hash: ClientSecretHash::Inline(cheap_hash("s3cr3t").replacen("argon2id", "argon2i", 1)),
    });
    assert_eq!(
        load(vec![entry]).unwrap_err(),
        ClientRegistryError::HashInvalid {
            client_id: "legacy-batch".to_owned(),
            source: ClientSecretHashError::NotArgon2id {
                algorithm: "argon2i".to_owned()
            }
        }
    );
}

#[test]
fn authenticate_with_secret_accepts_the_right_secret() {
    let registry = load(vec![secret_client("legacy-batch", "s3cr3t")]).unwrap();
    assert_eq!(
        registry
            .authenticate_with_secret("legacy-batch", &secret("s3cr3t"))
            .map(RegisteredClient::id),
        Ok("legacy-batch")
    );
}

#[test]
fn authenticate_with_secret_rejects_a_wrong_secret() {
    let registry = load(vec![secret_client("legacy-batch", "s3cr3t")]).unwrap();
    assert_eq!(
        registry
            .authenticate_with_secret("legacy-batch", &secret("guess"))
            .unwrap_err(),
        ClientLookupError::SecretMismatch {
            client_id: "legacy-batch".to_owned()
        }
    );
}

#[test]
fn authenticate_with_secret_rejects_an_unknown_client() {
    let registry = load(vec![secret_client("legacy-batch", "s3cr3t")]).unwrap();
    assert_eq!(
        registry
            .authenticate_with_secret("nobody", &secret("s3cr3t"))
            .unwrap_err(),
        ClientLookupError::UnknownClient {
            client_id: "nobody".to_owned()
        }
    );
}

#[test]
fn authenticate_with_secret_rejects_a_disabled_client_even_with_the_right_secret() {
    let mut entry = secret_client("legacy-batch", "s3cr3t");
    entry.enabled = false;
    let registry = load(vec![entry]).unwrap();
    assert_eq!(
        registry
            .authenticate_with_secret("legacy-batch", &secret("s3cr3t"))
            .unwrap_err(),
        ClientLookupError::ClientDisabled {
            client_id: "legacy-batch".to_owned()
        }
    );
}

#[test]
fn authenticate_with_secret_rejects_a_client_without_the_client_secret_method() {
    let registry = load(vec![federated_client("billing-worker", "k8s")]).unwrap();
    assert_eq!(
        registry
            .authenticate_with_secret("billing-worker", &secret("s3cr3t"))
            .unwrap_err(),
        ClientLookupError::MethodNotAllowed {
            client_id: "billing-worker".to_owned(),
            method: ClientAuthMethod::ClientSecret
        }
    );
}

#[test]
fn federated_client_accepts_a_client_listing_the_entry() {
    let registry = load(vec![federated_client("billing-worker", "k8s")]).unwrap();
    assert_eq!(
        registry
            .federated_client("billing-worker", "k8s")
            .map(RegisteredClient::id),
        Ok("billing-worker")
    );
}

#[test]
fn federated_client_rejects_a_client_not_listing_the_entry() {
    let registry = load(vec![secret_client("legacy-batch", "s3cr3t")]).unwrap();
    assert_eq!(
        registry
            .federated_client("legacy-batch", "k8s")
            .unwrap_err(),
        ClientLookupError::MethodNotAllowed {
            client_id: "legacy-batch".to_owned(),
            method: ClientAuthMethod::Federation {
                entry: "k8s".to_owned()
            }
        }
    );
}

#[test]
fn federated_client_rejects_unknown_and_disabled_clients() {
    let mut disabled = federated_client("disabled-worker", "k8s");
    disabled.enabled = false;
    let registry = load(vec![disabled]).unwrap();
    assert_eq!(
        registry.federated_client("nobody", "k8s").unwrap_err(),
        ClientLookupError::UnknownClient {
            client_id: "nobody".to_owned()
        }
    );
    assert_eq!(
        registry
            .federated_client("disabled-worker", "k8s")
            .unwrap_err(),
        ClientLookupError::ClientDisabled {
            client_id: "disabled-worker".to_owned()
        }
    );
}

#[test]
fn enabled_client_rejects_unknown_and_disabled_clients() {
    let mut disabled = client("disabled-worker");
    disabled.enabled = false;
    let registry = load(vec![client("billing-worker"), disabled]).unwrap();
    assert_eq!(
        registry
            .enabled_client("billing-worker")
            .map(RegisteredClient::id),
        Ok("billing-worker")
    );
    assert_eq!(
        registry.enabled_client("nobody").unwrap_err(),
        ClientLookupError::UnknownClient {
            client_id: "nobody".to_owned()
        }
    );
    assert_eq!(
        registry.enabled_client("disabled-worker").unwrap_err(),
        ClientLookupError::ClientDisabled {
            client_id: "disabled-worker".to_owned()
        }
    );
}

#[test]
fn a_client_for_anyone_is_enabled_with_no_labels_and_no_way_to_authenticate() {
    let anyone = RegisteredClient::anyone("never-registered");
    assert_eq!(anyone.id(), "never-registered");
    assert!(anyone.is_enabled());
    assert_eq!(anyone.labels(), &BTreeMap::new());
    assert_eq!(
        anyone.identity(),
        ClientIdentity {
            id: "never-registered".to_owned(),
            labels: BTreeMap::new(),
        }
    );
}

fn planted_client() -> ClientEntry {
    let mut entry = secret_client("planted", "planted-secret-7d41");
    entry.labels = BTreeMap::from([("team".to_owned(), "payments".to_owned())]);
    entry.methods.federation = vec!["k8s".to_owned()];
    entry
}

#[test]
fn the_summaries_are_the_clients_by_id_with_their_labels_and_method_names() {
    let mut disabled = client("disabled-one");
    disabled.enabled = false;
    let registry = load(vec![
        planted_client(),
        disabled,
        federated_client("worker", "k8s"),
    ])
    .unwrap();

    assert_eq!(
        registry.summaries(),
        vec![
            ClientSummary {
                id: "disabled-one".to_owned(),
                enabled: false,
                labels: BTreeMap::new(),
                methods: Vec::new(),
            },
            ClientSummary {
                id: "planted".to_owned(),
                enabled: true,
                labels: BTreeMap::from([("team".to_owned(), "payments".to_owned())]),
                methods: vec![
                    ClientAuthMethod::ClientSecret,
                    ClientAuthMethod::Federation {
                        entry: "k8s".to_owned()
                    },
                ],
            },
            ClientSummary {
                id: "worker".to_owned(),
                enabled: true,
                labels: BTreeMap::new(),
                methods: vec![ClientAuthMethod::Federation {
                    entry: "k8s".to_owned()
                }],
            },
        ]
    );
}

#[test]
fn a_summary_holds_neither_the_secret_hash_nor_the_secret() {
    let registry = load(vec![planted_client()]).unwrap();
    let hash = cheap_hash("planted-secret-7d41");

    let shown = format!("{:?}", registry.summaries());

    assert!(shown.contains("planted"), "{shown}");
    assert!(!shown.contains(&hash), "{shown}");
    assert!(!shown.contains("planted-secret-7d41"), "{shown}");
    assert!(!shown.contains("argon2"), "{shown}");
}

fn digests_of_a_file_holding(text: &str) -> BTreeMap<String, String> {
    let files = with_files(
        &[("/etc/clients/*.yaml", &["/etc/clients/a.yaml"])],
        &[("/etc/clients/a.yaml", text)],
    );
    load_with_files(vec![client("inline")], &["/etc/clients/*.yaml"], &files)
        .unwrap()
        .digests()
}

#[test]
fn every_loaded_client_has_a_digest_by_its_id_inline_or_from_a_file() {
    let digests = digests_of_a_file_holding("- id: from-a\n");

    assert_eq!(
        digests.keys().map(String::as_str).collect::<Vec<_>>(),
        ["from-a", "inline"]
    );
    assert!(
        digests.values().all(|digest| digest.starts_with("sha256:")),
        "{digests:?}"
    );
}

#[test]
fn a_change_of_one_client_of_a_file_changes_its_digest_and_no_other() {
    let before = digests_of_a_file_holding("- id: from-a\n");
    let after = digests_of_a_file_holding("- id: from-a\n  enabled: false\n");

    assert_ne!(before.get("from-a"), after.get("from-a"));
    assert_eq!(before.get("inline"), after.get("inline"));
}

#[test]
fn the_same_client_gives_the_same_digest_whichever_file_holds_it() {
    let digest_in = |path: &str| {
        let pattern = format!("{path}*");
        let files = with_files(&[(&pattern, &[path])], &[(path, "- id: shared\n")]);
        load_with_files(Vec::new(), &[&pattern], &files)
            .unwrap()
            .digests()
    };

    assert_eq!(digest_in("/etc/one/a.yaml"), digest_in("/srv/two/b.yaml"));
}
