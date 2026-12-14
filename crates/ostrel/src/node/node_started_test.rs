use ostrel_config::ClusterConfig;
use ostrel_core::audit::AuditAction;

use super::*;

fn config(yaml: &str) -> ClusterConfig {
    ClusterConfig::from_yaml(yaml).expect("the test config parses")
}

const MINIMAL: &str = "cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n";

#[test]
fn two_nodes_of_one_config_have_one_hash() {
    assert_eq!(config_hash(&config(MINIMAL)), config_hash(&config(MINIMAL)));
}

#[test]
fn a_config_that_differs_in_one_value_has_another_hash() {
    let other = format!("{MINIMAL}audit:\n  retention: 1h\n");

    assert_ne!(config_hash(&config(MINIMAL)), config_hash(&config(&other)));
}

#[test]
fn the_hash_is_a_sha256_digest_in_hex() {
    let hash = config_hash(&config(MINIMAL));

    let digest = hash.strip_prefix("sha256:").unwrap();
    assert_eq!(digest.len(), 64);
    assert!(digest.chars().all(|c| c.is_ascii_hexdigit()), "{hash}");
}

#[test]
fn a_started_node_is_recorded_with_its_version_its_config_hash_and_its_id() {
    let config = config(MINIMAL);

    let node_id = NodeId::generate();

    let entry = node_started("1.2.3", &config, node_id);

    assert_eq!(entry.action, AuditAction::NodeStarted);
    assert_eq!(entry.target, node_id.to_string());
    assert_eq!(
        entry.details,
        vec![
            ("version", "1.2.3".to_owned()),
            ("config_hash", config_hash(&config)),
        ]
    );
}

#[test]
fn the_retention_comes_from_the_audit_and_registry_sections() {
    let config = config(&format!(
        "{MINIMAL}audit:\n  retention: 2h\nregistry:\n  retained_revisions: 5\n"
    ));

    let retention = retention(&config);

    assert_eq!(retention.audit, std::time::Duration::from_secs(7_200));
    assert_eq!(retention.revisions.get(), 5);
}
