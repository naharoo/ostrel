use ostrel_auth::client::Federation;
use ostrel_auth::user_auth::UserAuth;
use ostrel_config::{ClusterConfig, SecretSource};

use super::*;
use crate::config_check::{CheckedConfig, Secrets};

const WITH_A_USER_ISSUER: &str = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
    require_client_auth: false
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
      - name: partners
        issuer: https://login.partner.example
        audiences: [ostrel-api]
";

fn checked() -> CheckedConfig {
    CheckedConfig::of(
        ClusterConfig::from_yaml(WITH_A_USER_ISSUER).expect("the fixture parses"),
        Secrets::Skip,
        &SecretSource {
            env_var: &|_| None,
            read_file: &|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
        },
    )
    .expect("the fixture checks")
}

fn names(targets: Vec<(String, Arc<ostrel_auth::client::JwksCache>)>) -> Vec<String> {
    targets.into_iter().map(|(name, _keys)| name).collect()
}

#[test]
fn the_key_sets_of_the_user_issuers_are_warmed_with_the_rest() {
    let checked = checked();
    let users = UserAuth::verified(checked.user_tokens);

    let targets = warmed_key_sets(&checked.federation, checked.control.as_ref(), &users);

    assert_eq!(
        names(targets),
        [
            "https://idp.acme.com".to_owned(),
            "https://login.partner.example".to_owned()
        ]
    );
}

#[test]
fn a_node_that_reads_user_claims_unverified_warms_no_user_key_set() {
    let checked = checked();
    let users = UserAuth::unverified_claims();

    let targets = warmed_key_sets(&checked.federation, checked.control.as_ref(), &users);

    assert!(names(targets).is_empty());
}

#[test]
fn a_node_with_no_user_issuer_warms_the_key_sets_of_its_federation_alone() {
    let checked = checked();
    let federation = Federation::new(
        Vec::new(),
        &checked.cel,
        ostrel_auth::client::JwksRefreshPolicy::new(
            std::time::Duration::from_mins(10),
            std::time::Duration::from_secs(30),
        )
        .expect("the policy holds"),
    )
    .expect("an empty federation builds");

    let targets = warmed_key_sets(&federation, None, &UserAuth::verified(None));

    assert!(names(targets).is_empty());
}
