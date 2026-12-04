use std::ffi::OsString;
use std::io;

use ostrel_config::{ClusterConfig, SecretResolutionError, SecretSource};

use super::*;

/// A node whose Redis URL and signing keys are both references.
const WITH_SECRETS: &str = "\
cluster:
  name: test-cluster
backend:
  kind: redis
  redis:
    url_env: OSTREL_REDIS_URL
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
control:
  ui:
    enabled: false
auth:
  client:
    issuer: https://ostrel.internal.acme.com
    signing_keys_file: /run/secrets/signing-keys.json
";

fn config() -> ClusterConfig {
    ClusterConfig::from_yaml(WITH_SECRETS).expect("the fixture's config parses")
}

fn nothing() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    }
}

#[test]
fn every_reference_that_cannot_be_read_is_reported_at_its_config_key() {
    let problems = unreadable_secrets(&config(), &nothing());

    assert_eq!(
        problems,
        vec![
            SecretProblem {
                key: "backend.redis.url".to_owned(),
                source: SecretResolutionError::EnvVarNotSet {
                    var: "OSTREL_REDIS_URL".to_owned()
                },
            },
            SecretProblem {
                key: "auth.client.signing_keys".to_owned(),
                source: SecretResolutionError::FileUnreadable {
                    path: "/run/secrets/signing-keys.json".into(),
                    source: io::Error::from(io::ErrorKind::NotFound),
                },
            },
        ]
    );
}

#[test]
fn a_problem_reads_as_its_config_key_and_what_was_wrong_with_it() {
    let problem = SecretProblem {
        key: "backend.redis.url".to_owned(),
        source: SecretResolutionError::EnvVarEmpty {
            var: "OSTREL_REDIS_URL".to_owned(),
        },
    };

    assert_eq!(
        problem.to_string(),
        "backend.redis.url: environment variable `OSTREL_REDIS_URL` is empty"
    );
}

#[test]
fn a_config_whose_references_all_read_has_no_problem() {
    let source = SecretSource {
        env_var: &|name| (name == "OSTREL_REDIS_URL").then(|| OsString::from("redis://localhost/")),
        read_file: &|_| Ok(b"{\"keys\":[]}".to_vec()),
    };

    assert_eq!(unreadable_secrets(&config(), &source), Vec::new());
}

#[test]
fn a_config_with_no_reference_at_all_has_no_problem() {
    let without = ClusterConfig::from_yaml(
        "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
control:
  ui:
    enabled: false
",
    )
    .expect("the config parses");

    assert_eq!(unreadable_secrets(&without, &nothing()), Vec::new());
}
