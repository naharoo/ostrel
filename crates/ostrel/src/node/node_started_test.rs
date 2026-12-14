use ostrel_config::{CanonicalConfig, ClusterConfig};
use ostrel_core::audit::AuditAction;

use super::*;

fn config(yaml: &str) -> ClusterConfig {
    ClusterConfig::from_yaml(yaml).expect("the test config parses")
}

const MINIMAL: &str = "cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n";

fn canonical(yaml: &str) -> CanonicalConfig {
    CanonicalConfig::of(&config(yaml)).expect("the test config renders")
}

#[test]
fn a_started_node_is_recorded_with_its_version_its_config_hash_and_its_id() {
    let canonical = canonical(MINIMAL);

    let node_id = NodeId::generate();

    let entry = node_started("1.2.3", &canonical, node_id);

    assert_eq!(entry.action, AuditAction::NodeStarted);
    assert_eq!(entry.target, node_id.to_string());
    assert_eq!(
        entry.details,
        vec![
            ("version", "1.2.3".to_owned()),
            ("config_hash", canonical.hash()),
        ]
    );
}

#[test]
fn the_config_hash_is_the_digest_of_the_canonical_rendering_whatever_the_build() {
    let entry = node_started("1.2.3", &canonical(MINIMAL), NodeId::generate());

    assert_eq!(
        entry.details[1],
        (
            "config_hash",
            "sha256:03ed24203f6b35a90db83715659acdcdc00578b6ae24e4cd22ebb4e6f3161cf3".to_owned()
        )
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

#[test]
fn the_revision_age_is_the_longest_timeout_plus_the_longer_of_result_retention_and_dedup_window_plus_a_day() {
    let config = config(&format!(
        "{MINIMAL}caps:\n  max_timeout: 3h\n  max_result_retention: 2d\n  max_dedup_window: 36h\n"
    ));

    assert_eq!(
        retention(&config).revision_age,
        Duration::from_hours(3 + 48 + 24)
    );
}

#[test]
fn the_revision_age_takes_the_dedup_window_where_it_is_longer_than_result_retention() {
    let config = config(&format!(
        "{MINIMAL}caps:\n  max_timeout: 3h\n  max_result_retention: 1h\n  max_dedup_window: 36h\n"
    ));

    assert_eq!(
        retention(&config).revision_age,
        Duration::from_hours(3 + 36 + 24)
    );
}
