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
            "sha256:1bc7666227eb23b1813f0db3533af94f4f42c2b8e0c26b5b9f880a0aecdb9b88".to_owned()
        )
    );
}

#[test]
fn the_retention_comes_from_the_audit_and_registry_sections() {
    let config = config(&format!(
        "{MINIMAL}audit:\n  retention: 2h\nregistry:\n  retained_revisions: 5\n"
    ));

    let retention = retention(&config);

    assert_eq!(retention.audit, Duration::from_secs(7_200));
    assert_eq!(retention.revisions.get(), 5);
}

#[test]
fn the_revision_age_is_the_longest_timeout_plus_the_longer_of_result_retention_and_dedup_window_plus_a_day()
 {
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

#[tokio::test]
async fn the_sweepers_of_a_node_delete_a_revision_once_the_age_the_config_sums_to_has_passed() {
    use std::sync::Arc;

    use bytes::Bytes;
    use ostrel_backend::types::{RevisionWrite, Seq};
    use ostrel_backend::{Backend, ManualClock};
    use ostrel_backend_memory::MemoryBackend;
    use ostrel_core::jitter::IntervalJitter;
    use ostrel_core::sweepers::{SweepPass, Sweepers};
    use ostrel_gateway_proto::identifiers::ContractPackage;
    use ostrel_values::Ts;

    let config = config(&format!(
        "{MINIMAL}registry:\n  retained_revisions: 1\ncaps:\n  max_timeout: 1h\n  max_result_retention: 1h\n  max_dedup_window: 1h\n"
    ));
    let start = Ts::try_from(1_767_225_600_000_000).unwrap();
    let clock = Arc::new(ManualClock::new(start));
    let backend =
        MemoryBackend::new(Arc::<ManualClock>::clone(&clock)).with_retention(retention(&config));
    let orders: ContractPackage = "acme.orders.v1".parse().unwrap();
    for (expect, digit) in [(0_u64, "1"), (1, "2")] {
        let write = RevisionWrite {
            package: orders.clone(),
            content_hash: format!("sha256:{digit:0>64}").parse().unwrap(),
            descriptor_set: Bytes::from_static(b"x"),
            pushed_by: "admin".to_owned(),
            forced: false,
            change_summary: String::new(),
        };
        backend
            .put_revision(write, Seq::from(expect))
            .await
            .unwrap();
    }
    let sweepers = Sweepers::new(
        &backend,
        &*clock,
        &config.housekeeping,
        IntervalJitter::UNIFORM,
    );
    let age = Duration::from_hours(1 + 1 + 24);

    clock
        .advance(age.saturating_sub(Duration::from_micros(1)))
        .unwrap();
    let before = sweepers.pass().await;
    clock.advance(Duration::from_micros(1)).unwrap();
    let after = sweepers.pass().await;

    assert_eq!(
        (before, after),
        (
            SweepPass {
                deleted: 0,
                failed: Vec::new()
            },
            SweepPass {
                deleted: 1,
                failed: Vec::new()
            }
        )
    );
    assert_eq!(backend.revisions(&orders).await.unwrap().len(), 1);
}
