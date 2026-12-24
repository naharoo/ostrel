use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{CallState, RevisionMeta, RevisionNumber, RevisionWrite, Seq};
use ostrel_backend::{BackendError, ManualClock};
use ostrel_gateway_proto::canonical_descriptor_set::{ContentHash, canonicalize};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_values::Ts;

use super::*;
use crate::breaking_changes::{
    BreakingChange, BreakingChangeKind, BreakingRule, FieldType, ReadContractError, ScalarType,
};
use crate::contract_descriptor::ElementPath;
use crate::contract_descriptor::test_support::{ORDERS_FILE, op, orders_pool, package, pool_of};
use crate::contract_ops::{OptionsError, read_contract_ops};
use crate::latest_revisions::LatestRevisions;
use crate::pipeline::test_support::{
    CLUSTER_YAML, V1, V1_ADDITIVE, V1_BREAKING, V1_WITHOUT_CANCEL, acme_team, admin, config,
    encrypting_rules_of, forced, orders_set, orders_team, pipeline, request, rules, rules_of,
    stranger, stranger_ci,
};
use crate::schema_validation::IgnoredValidateRule;
use crate::schema_validation::test_support::{VALIDATE_FILE, VALIDATE_PROTO};
use crate::servability::{Unservable, UnservableLabel};
use crate::test_backend::{FakeBackend, revision_write};
use ostrel_config::ClusterConfig;

struct Cluster {
    backend: FakeBackend,
    revisions: LatestRevisions,
    pipeline: ContractPipeline,
}

impl Cluster {
    fn new() -> Self {
        Self {
            backend: FakeBackend::new(),
            revisions: LatestRevisions::new(rules()),
            pipeline: pipeline(),
        }
    }

    /// A cluster that has a payload encryption provider.
    fn encrypting() -> Self {
        let config = config();
        Self {
            backend: FakeBackend::new(),
            revisions: LatestRevisions::new(encrypting_rules_of(&config)),
            pipeline: ContractPipeline::new(
                encrypting_rules_of(&config),
                &config.registry.ownership,
                Arc::new(ManualClock::new(Ts::UNIX_EPOCH)),
            )
            .expect("test ownership rules compile"),
        }
    }

    fn of(config: &ClusterConfig) -> Self {
        Self {
            backend: FakeBackend::new(),
            revisions: LatestRevisions::new(rules_of(config)),
            pipeline: ContractPipeline::new(
                rules_of(config),
                &config.registry.ownership,
                Arc::new(ManualClock::new(Ts::UNIX_EPOCH)),
            )
            .expect("test ownership rules compile"),
        }
    }

    async fn push(
        &self,
        principal: &ControlPrincipal,
        request: &PushRequest,
    ) -> Result<PushReport, PipelineError> {
        self.pipeline
            .push(&self.backend, &self.revisions, principal, request)
            .await
    }

    async fn check(
        &self,
        principal: &ControlPrincipal,
        request: &PushRequest,
    ) -> Result<CheckReport, PipelineError> {
        self.pipeline
            .check(&self.backend, &self.revisions, principal, request)
            .await
    }

    /// Pushes `body` as an admin, which must succeed.
    async fn pushed(&self, body: &str) -> PushReport {
        self.push(&admin(), &request(body))
            .await
            .expect("the setup push succeeds")
    }
}

fn content_hash(body: &str) -> ContentHash {
    canonicalize(&orders_set(body))
        .unwrap()
        .content_hash()
        .clone()
}

fn first() -> RevisionNumber {
    RevisionNumber::FIRST
}

fn revision(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

fn billing_package() -> ContractPackage {
    "acme.billing.v1".parse().unwrap()
}

/// A write of an `acme.billing.v1` contract with `messages` as its body, as another node pushes it.
fn billing_write(messages: &str) -> RevisionWrite {
    let set = pool_of(&[(
        "acme/billing/v1/billing.proto",
        &format!("syntax = \"proto3\";\npackage acme.billing.v1;\n{messages}"),
    )])
    .encode_to_vec();
    revision_write(&billing_package(), &set)
}

const CREATE: &str = "acme.orders.v1.Orders/Create";
const CANCEL: &str = "acme.orders.v1.Orders/Cancel";

fn type_change() -> BreakingChange {
    BreakingChange {
        path: ElementPath::literal("acme.orders.v1.Order.id"),
        kind: BreakingChangeKind::FieldTypeChanged {
            old: FieldType::Scalar(ScalarType::String),
            new: FieldType::Scalar(ScalarType::Int64),
        },
    }
}

// The write and its report.

#[tokio::test]
async fn the_first_push_writes_revision_1_with_its_push_metadata() {
    let cluster = Cluster::new();

    let report = cluster.push(&orders_team(), &request(V1)).await.unwrap();

    assert_eq!(
        (report, cluster.backend.stored_revisions(&package())),
        (
            PushReport {
                revision: first(),
                change: RevisionChange::Written { seq: Seq::from(1) },
                checked: CheckReport {
                    content_hash: content_hash(V1),
                    previous: None,
                    warnings: vec![],
                    removed_ops: vec![],
                    forced_changes: vec![],
                },
            },
            vec![RevisionMeta {
                package: package(),
                revision: first(),
                content_hash: content_hash(V1),
                pushed_by: "olga".to_owned(),
                pushed_at: Ts::UNIX_EPOCH,
                forced: false,
                change_summary: "first revision".to_owned(),
            }]
        )
    );
}

#[tokio::test]
async fn the_stored_descriptor_set_is_the_canonical_one() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;

    let stored = cluster
        .backend
        .revision(&package(), first())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        stored.descriptor_set,
        Bytes::from(canonicalize(&orders_set(V1)).unwrap().into_bytes())
    );
}

#[tokio::test]
async fn a_compatible_push_writes_the_next_revision_checked_against_the_latest() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;

    let report = cluster
        .push(&orders_team(), &request(V1_ADDITIVE))
        .await
        .unwrap();

    assert_eq!(
        (
            report.revision,
            report.checked.previous,
            cluster.backend.stored_revisions(&package())[1]
                .change_summary
                .clone()
        ),
        (
            revision(2),
            Some(first()),
            "compatible with revision 1".to_owned()
        )
    );
}

#[tokio::test]
async fn a_push_that_returned_is_the_latest_revision_of_the_node_that_took_it() {
    let cluster = Cluster::new();

    let report = cluster.pushed(V1).await;

    assert_eq!(
        cluster
            .revisions
            .contract(&package())
            .map(|loaded| loaded.meta().revision),
        Some(report.revision),
        "a responder registering the moment the push returns finds the contract, without waiting for a notification"
    );
}

#[tokio::test]
async fn a_push_that_returned_is_the_latest_revision_where_no_notification_and_no_subscription_reaches_the_node()
 {
    let cluster = Cluster::new();
    cluster.backend.drop_notifications();
    cluster.backend.refuse_subscriptions();

    let report = cluster.pushed(V1).await;

    assert_eq!(
        cluster
            .revisions
            .contract(&package())
            .map(|loaded| loaded.meta().revision),
        Some(report.revision)
    );
}

#[tokio::test]
async fn a_push_whose_write_the_backend_refuses_fails_and_the_node_believes_no_revision() {
    let cluster = Cluster::new();
    cluster.backend.refuse_next_put_revision();

    let result = cluster.push(&admin(), &request(V1)).await;

    assert!(
        matches!(
            result,
            Err(PipelineError::Backend(BackendError::NotExecuted { .. }))
        ),
        "{result:?}"
    );
    assert_eq!(cluster.backend.stored_revisions(&package()), []);
    assert_eq!(
        cluster
            .revisions
            .contract(&package())
            .map(|loaded| loaded.meta().revision),
        None
    );
    assert_eq!(cluster.revisions.snapshot().seq, Seq::from(0));
}

#[tokio::test]
async fn a_push_whose_answer_is_lost_fails_and_repeated_it_returns_the_revision_that_was_written() {
    let cluster = Cluster::new();
    cluster.backend.lose_the_answer_of_the_next_put_revision();

    let lost = cluster.push(&admin(), &request(V1)).await;

    assert!(
        matches!(
            lost,
            Err(PipelineError::Backend(BackendError::Ambiguous { .. }))
        ),
        "{lost:?}"
    );
    let written = cluster.backend.stored_revisions(&package());
    assert_eq!(written.len(), 1, "the write was applied");
    assert_eq!(
        cluster
            .revisions
            .contract(&package())
            .map(|loaded| loaded.meta().revision),
        None,
        "the node read nothing back from an answer it never got"
    );

    let repeated = cluster
        .push(&admin(), &request(V1))
        .await
        .expect("the repeat finds the write that was applied");

    assert_eq!(repeated.change, RevisionChange::Unchanged);
    assert_eq!(repeated.revision, written[0].revision);
    assert_eq!(cluster.backend.stored_revisions(&package()).len(), 1);
    assert_eq!(
        cluster
            .revisions
            .contract(&package())
            .map(|loaded| loaded.meta().revision),
        Some(written[0].revision),
        "the node serves the revision that is written"
    );
}

#[derive(Clone, Default)]
struct LogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl LogBuffer {
    fn text(&self) -> String {
        String::from_utf8(
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
        .expect("a log is text")
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test]
async fn a_push_whose_written_revision_the_node_cannot_read_back_is_still_ok_and_names_the_revision_and_the_next_sync_follows_it()
 {
    let cluster = Cluster::new();
    let log = LogBuffer::default();
    let _installed = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(log.clone())
            .with_ansi(false)
            .finish(),
    );
    cluster.backend.fail_contracts_reads_after_the_next_write(1);

    let report = cluster
        .push(&admin(), &request(V1))
        .await
        .expect("the write happened, so the push is not reported as failed");

    assert_eq!(report.change, RevisionChange::Written { seq: Seq::from(1) });
    assert!(
        log.text()
            .contains(&format!("revision={}", report.revision)),
        "the warning names the revision that was written: {}",
        log.text()
    );
    assert_eq!(
        cluster
            .revisions
            .contract(&package())
            .map(|loaded| loaded.meta().revision),
        None,
        "the node did not read the revision back"
    );

    cluster
        .revisions
        .sync(&cluster.backend)
        .await
        .expect("the next sync reads it");
    assert_eq!(
        cluster
            .revisions
            .contract(&package())
            .map(|loaded| loaded.meta().revision),
        Some(report.revision),
        "and the revision becomes the node's latest"
    );
}

#[tokio::test]
async fn an_identical_push_is_a_no_op_returning_the_existing_revision() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;

    let report = cluster.push(&orders_team(), &request(V1)).await.unwrap();

    assert_eq!(
        (
            report.revision,
            report.change,
            cluster.backend.stored_revisions(&package()).len(),
            cluster.backend.seq()
        ),
        (first(), RevisionChange::Unchanged, 1, Seq::from(1))
    );
}

#[tokio::test]
async fn a_check_runs_the_pipeline_without_writing() {
    let cluster = Cluster::new();

    let report = cluster
        .check(
            &acme_team(),
            &PushRequest {
                package: "acme.billing.v1".to_owned(),
                descriptor_set: Bytes::from(
                    pool_of(&[(
                        "acme/billing/v1/billing.proto",
                        "syntax = \"proto3\";\npackage acme.billing.v1;\nmessage M {}",
                    )])
                    .encode_to_vec(),
                ),
                mode: PushMode::Normal,
            },
        )
        .await;

    assert_eq!(
        (
            report.expect("the check passes").previous,
            cluster.backend.put_revision_calls()
        ),
        (None, 0)
    );
}

#[tokio::test]
async fn a_check_compares_with_the_latest_revision_in_the_backend() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;

    let result = cluster.check(&orders_team(), &request(V1_BREAKING)).await;

    let Err(PipelineError::Breaking(changes)) = result else {
        panic!("expected breaking changes, got {result:?}");
    };
    assert_eq!(changes.as_slice(), [type_change()]);
}

// Each step's failure, in order.

#[tokio::test]
async fn parsing_comes_before_ownership() {
    let cluster = Cluster::new();
    let garbage = PushRequest {
        package: "globex.v1".to_owned(),
        descriptor_set: Bytes::from_static(b"not a descriptor set"),
        mode: PushMode::Normal,
    };

    let result = cluster.check(&stranger(), &garbage).await;

    let Err(PipelineError::Link(error)) = result else {
        panic!("expected a link error, got {result:?}");
    };
    assert_eq!(
        error,
        LinkError::Canonical(canonicalize(b"not a descriptor set").unwrap_err())
    );
}

/// A set that decodes but does not link: the import of `ostrel/options.proto` and the rest of the closure is missing.
fn unlinkable_set() -> Bytes {
    use prost_reflect::prost::Message as _;
    use prost_reflect::prost_types::FileDescriptorSet;
    Bytes::from(
        FileDescriptorSet {
            file: orders_pool(V1)
                .file_descriptor_protos()
                .filter(|file| file.name() == ORDERS_FILE)
                .cloned()
                .collect(),
        }
        .encode_to_vec(),
    )
}

fn unlinkable_request(package: &str) -> PushRequest {
    PushRequest {
        package: package.to_owned(),
        descriptor_set: unlinkable_set(),
        mode: PushMode::Normal,
    }
}

#[tokio::test]
async fn a_principal_with_no_role_and_no_grant_is_refused_by_ownership_before_the_set_links() {
    let result = Cluster::new()
        .check(&stranger_ci(), &unlinkable_request("acme.orders.v1"))
        .await;

    let Err(PipelineError::Ownership(error)) = result else {
        panic!("expected an ownership error, got {result:?}");
    };
    assert_eq!(
        error,
        OwnershipError::NotOwner {
            package: "acme.orders.v1".to_owned(),
            prefix: "acme.orders.".to_owned(),
        }
    );
}

#[tokio::test]
async fn a_viewer_with_no_grant_is_refused_by_ownership_before_the_set_links() {
    let result = Cluster::new()
        .check(&acme_team(), &unlinkable_request("acme.orders.v1"))
        .await;

    let Err(PipelineError::Ownership(error)) = result else {
        panic!("expected an ownership error, got {result:?}");
    };
    assert_eq!(
        error,
        OwnershipError::NotOwner {
            package: "acme.orders.v1".to_owned(),
            prefix: "acme.orders.".to_owned(),
        }
    );
}

#[tokio::test]
async fn a_principal_with_no_role_is_refused_a_package_no_rule_owns_before_the_package_is_looked_for_in_the_set()
 {
    let result = Cluster::new()
        .push(&stranger_ci(), &request_for_package("globex.v1"))
        .await;

    let Err(PipelineError::Ownership(error)) = result else {
        panic!("expected an ownership error, got {result:?}");
    };
    assert_eq!(
        error,
        OwnershipError::AdminOnly {
            package: "globex.v1".to_owned(),
        }
    );
}

fn request_for_package(package: &str) -> PushRequest {
    PushRequest {
        package: package.to_owned(),
        ..request(V1)
    }
}

#[tokio::test]
async fn a_granted_principal_still_gets_the_link_error_of_its_set() {
    let result = Cluster::new()
        .check(&orders_team(), &unlinkable_request("acme.orders.v1"))
        .await;

    let Err(PipelineError::Link(LinkError::Unlinkable { .. })) = result else {
        panic!("expected an unlinkable error, got {result:?}");
    };
}

#[tokio::test]
async fn a_granted_principal_whose_set_lacks_the_requested_package_is_refused_for_it() {
    let result = Cluster::new()
        .check(&orders_team(), &request_for_package("acme.orders.v2"))
        .await;

    let Err(PipelineError::Link(error)) = result else {
        panic!("expected a link error, got {result:?}");
    };
    assert_eq!(
        error,
        LinkError::PackageNotInSet {
            package: "acme.orders.v2".to_owned(),
        }
    );
}

const UNVERSIONED: &str = r#"
syntax = "proto3";
package acme.orders;
import "ostrel/options.proto";
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { timeout: "soon" }; } }
"#;

fn unversioned_request() -> PushRequest {
    PushRequest {
        package: "acme.orders".to_owned(),
        descriptor_set: Bytes::from(pool_of(&[(ORDERS_FILE, UNVERSIONED)]).encode_to_vec()),
        mode: PushMode::Normal,
    }
}

#[tokio::test]
async fn ownership_comes_before_naming() {
    let result = Cluster::new()
        .check(&stranger(), &unversioned_request())
        .await;

    let Err(PipelineError::Ownership(error)) = result else {
        panic!("expected an ownership error, got {result:?}");
    };
    assert_eq!(
        error,
        OwnershipError::NotOwner {
            package: "acme.orders".to_owned(),
            prefix: "acme.".to_owned(),
        }
    );
}

#[tokio::test]
async fn naming_comes_before_options() {
    let result = Cluster::new()
        .check(&acme_team(), &unversioned_request())
        .await;

    let Err(PipelineError::Naming(errors)) = result else {
        panic!("expected naming errors, got {result:?}");
    };
    assert_eq!(
        errors.as_slice(),
        [NamingError::PackageVersion {
            package: "acme.orders".to_owned(),
            source: "acme.orders".parse::<ContractPackage>().unwrap_err(),
        }]
    );
}

const BAD_TIMEOUT_ON_BROADCAST_STREAM: &str = r#"
message M {}
service Orders {
  rpc Create(M) returns (stream M) { option (ostrel.op) = { dispatch: BROADCAST timeout: "soon" }; }
}
"#;

#[tokio::test]
async fn options_come_before_the_semantic_rules() {
    let cluster = Cluster::new();
    let expected = read_contract_ops(
        &orders_pool(BAD_TIMEOUT_ON_BROADCAST_STREAM),
        &package(),
        rules().policy(),
    )
    .errors;

    let result = cluster
        .check(&orders_team(), &request(BAD_TIMEOUT_ON_BROADCAST_STREAM))
        .await;

    let Err(PipelineError::Options(errors)) = result else {
        panic!("expected options errors, got {result:?}");
    };
    assert_eq!(
        (
            errors.as_slice(),
            matches!(expected.as_slice(), [OptionsError::Invalid { .. }])
        ),
        (expected.as_slice(), true)
    );
}

const BROADCAST_STREAM_WITH_BAD_CEL: &str = r#"
message M {}
service Orders {
  rpc Create(M) returns (stream M) { option (ostrel.op) = { dispatch: BROADCAST authz: { call: "nope" } }; }
}
"#;

#[tokio::test]
async fn the_semantic_rules_come_before_cel() {
    let rules = rules();
    let ops = read_contract_ops(
        &orders_pool(BROADCAST_STREAM_WITH_BAD_CEL),
        &package(),
        rules.policy(),
    );
    let expected = rules.check_semantics(&ops.ops).unwrap_err();

    let result = Cluster::new()
        .check(&orders_team(), &request(BROADCAST_STREAM_WITH_BAD_CEL))
        .await;

    let Err(PipelineError::Semantic(errors)) = result else {
        panic!("expected semantic rule errors, got {result:?}");
    };
    assert_eq!(
        (errors.errors()[0].rule, errors),
        (SemanticRule::BroadcastRequiresUnary, expected)
    );
}

const BAD_CEL_OVER_CAP: &str = r#"
message M {}
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { authz: { call: "nope" } timeout: "5h" }; }
}
"#;

#[tokio::test]
async fn cel_comes_before_caps() {
    let result = Cluster::new()
        .check(&orders_team(), &request(BAD_CEL_OVER_CAP))
        .await;

    let Err(PipelineError::Cel(errors)) = result else {
        panic!("expected CEL errors, got {result:?}");
    };
    assert_eq!(
        errors.as_slice(),
        [CelError {
            path: ElementPath::literal("acme.orders.v1.Orders/Create#ostrel.op.authz.call"),
            source: ostrel_auth::cel::CompileError::UnknownVariable {
                name: "nope".to_owned(),
            },
        }]
    );
}

const OVER_CAP_EXPOSED_NOWHERE: &str = r#"
message M {}
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { timeout: "5h" expose: ["nowhere"] }; }
}
"#;

#[tokio::test]
async fn caps_come_before_servability() {
    let rules = rules();
    let ops = read_contract_ops(
        &orders_pool(OVER_CAP_EXPOSED_NOWHERE),
        &package(),
        rules.policy(),
    );
    let caps = rules.policy().check_caps(ops.ops[0].policy()).unwrap_err();

    let result = Cluster::new()
        .check(&orders_team(), &request(OVER_CAP_EXPOSED_NOWHERE))
        .await;

    let Err(PipelineError::Caps(errors)) = result else {
        panic!("expected caps errors, got {result:?}");
    };
    assert_eq!(
        errors.as_slice(),
        [OpCapsExceeded {
            op: op(CREATE),
            caps,
        }]
    );
}

const V1_BREAKING_EXPOSED_NOWHERE: &str = r#"
message Order { int64 id = 1; }
message Created { string id = 1; }
service Orders { rpc Create(Order) returns (Created) { option (ostrel.op) = { expose: ["internal", "nowhere"] }; } }
"#;

#[tokio::test]
async fn servability_comes_before_the_breaking_change_check() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;

    let result = cluster
        .check(&orders_team(), &request(V1_BREAKING_EXPOSED_NOWHERE))
        .await;

    let Err(PipelineError::NotServable(errors)) = result else {
        panic!("expected servability errors, got {result:?}");
    };
    assert_eq!(
        errors.as_slice(),
        [UnservableOp {
            op: op(CREATE),
            path: ElementPath::literal("acme.orders.v1.Orders/Create#ostrel.op.expose"),
            unservable: UnservableLabel {
                label: "nowhere".to_owned(),
                reason: Unservable::NoListener,
            },
        }]
    );
}

#[tokio::test]
async fn a_label_inherited_from_the_service_points_at_the_service_defaults() {
    let body = r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { expose: ["public"] };
  rpc Chat(stream M) returns (stream M);
}
"#;

    let result = Cluster::new().check(&orders_team(), &request(body)).await;

    let Err(PipelineError::NotServable(errors)) = result else {
        panic!("expected servability errors, got {result:?}");
    };
    assert_eq!(
        errors.as_slice(),
        [UnservableOp {
            op: op("acme.orders.v1.Orders/Chat"),
            path: ElementPath::literal("acme.orders.v1.Orders#ostrel.service_defaults.expose"),
            unservable: UnservableLabel {
                label: "public".to_owned(),
                reason: Unservable::ExchangePatternUnsupported {
                    exchange_pattern:
                        ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern::Channel,
                    dispatch: ostrel_gateway_proto::ostrel::Dispatch::Unicast,
                },
            },
        }]
    );
}

#[tokio::test]
async fn the_breaking_change_check_fails_a_breaking_push() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;

    let result = cluster.push(&orders_team(), &request(V1_BREAKING)).await;

    let Err(PipelineError::Breaking(changes)) = result else {
        panic!("expected breaking changes, got {result:?}");
    };
    assert_eq!(
        (
            changes.as_slice(),
            cluster.backend.stored_revisions(&package()).len()
        ),
        ([type_change()].as_slice(), 1)
    );
}

#[tokio::test]
async fn a_latest_revision_that_cannot_be_read_blocks_the_breaking_change_check() {
    let unreadable = r#"
message Order { string id = 1; }
message Created { string id = 1; }
service Orders { rpc Create(Order) returns (Created) { option (ostrel.op) = { timeout: "soon" }; } }
"#;
    let cluster = Cluster::new();
    cluster
        .backend
        .store(revision_write(&package(), &orders_set(unreadable)));

    let result = cluster.push(&orders_team(), &request(V1)).await;

    let Err(PipelineError::UnreadableLatest(error)) = result else {
        panic!("expected an unreadable latest revision, got {result:?}");
    };
    assert!(
        matches!(
            &error,
            ReadContractError::InvalidOptions { op: unreadable_op, .. }
                if *unreadable_op == op(CREATE)
        ),
        "unexpected error {error:?}"
    );
}

// Force.

#[tokio::test]
async fn an_admin_forces_a_breaking_push_and_it_is_recorded_as_forced() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;

    let report = cluster.push(&admin(), &forced(V1_BREAKING)).await.unwrap();
    let stored = &cluster.backend.stored_revisions(&package())[1];

    assert_eq!(
        (
            report.revision,
            report.checked.forced_changes,
            stored.forced,
            stored.change_summary.clone()
        ),
        (
            revision(2),
            vec![type_change()],
            true,
            format!(
                "forced over 1 breaking changes from revision 1: {}",
                type_change()
            )
        )
    );
}

#[tokio::test]
async fn a_forced_push_without_breaking_changes_is_not_recorded_as_forced() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;

    cluster.push(&admin(), &forced(V1_ADDITIVE)).await.unwrap();

    assert!(!cluster.backend.stored_revisions(&package())[1].forced);
}

#[tokio::test]
async fn force_by_a_non_admin_is_rejected() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;

    let result = cluster.push(&orders_team(), &forced(V1_BREAKING)).await;

    let Err(PipelineError::Ownership(error)) = result else {
        panic!("expected an ownership error, got {result:?}");
    };
    assert_eq!(
        error,
        OwnershipError::ForceRequiresAdmin {
            subject: "olga".to_owned(),
        }
    );
}

// Rpc removal.

#[tokio::test]
async fn removing_an_rpc_without_registrations_or_calls_is_allowed_and_recorded() {
    let cluster = Cluster::new();
    cluster.pushed(V1_ADDITIVE).await;

    let report = cluster
        .push(&orders_team(), &request(V1_WITHOUT_CANCEL))
        .await
        .unwrap();

    assert_eq!(
        (
            report.checked.removed_ops,
            cluster.backend.stored_revisions(&package())[1]
                .change_summary
                .clone()
        ),
        (
            vec![op(CANCEL)],
            format!("compatible with revision 1; removed ops: {CANCEL}")
        )
    );
}

#[tokio::test]
async fn removing_an_rpc_with_a_live_registration_is_rpc_deleted() {
    let cluster = Cluster::new();
    cluster.pushed(V1_ADDITIVE).await;
    cluster.backend.add_member(&op(CANCEL), "eu");

    let result = cluster.push(&admin(), &forced(V1_WITHOUT_CANCEL)).await;

    let Err(PipelineError::Breaking(changes)) = result else {
        panic!("expected breaking changes, got {result:?}");
    };
    assert_eq!(
        changes.as_slice(),
        [BreakingChange {
            path: ElementPath::literal(CANCEL),
            kind: BreakingChangeKind::RpcDeleted,
        }]
    );
}

#[tokio::test]
async fn removing_an_rpc_with_a_non_terminal_call_is_rpc_deleted() {
    let cluster = Cluster::new();
    cluster.pushed(V1_ADDITIVE).await;
    cluster.backend.add_call(&op(CANCEL), CallState::Running);

    let result = cluster
        .push(&orders_team(), &request(V1_WITHOUT_CANCEL))
        .await;

    let Err(PipelineError::Breaking(changes)) = result else {
        panic!("expected breaking changes, got {result:?}");
    };
    assert_eq!(
        changes
            .as_slice()
            .iter()
            .map(BreakingChange::rule)
            .collect::<Vec<_>>(),
        [BreakingRule::RpcDeleted]
    );
}

// Optimistic concurrency.

#[tokio::test]
async fn a_seq_mismatch_reruns_the_breaking_check_once_and_then_writes() {
    let cluster = Cluster::new();
    cluster
        .backend
        .interleave_before_put(billing_write("message A {}"));

    let report = cluster.push(&orders_team(), &request(V1)).await.unwrap();

    assert_eq!(
        (
            report.revision,
            report.change,
            cluster.backend.put_revision_calls()
        ),
        (first(), RevisionChange::Written { seq: Seq::from(2) }, 2)
    );
}

#[tokio::test]
async fn a_second_seq_mismatch_is_a_conflict() {
    let cluster = Cluster::new();
    cluster
        .backend
        .interleave_before_put(billing_write("message A {}"));
    cluster
        .backend
        .interleave_before_put(billing_write("message B {}"));

    let result = cluster.push(&orders_team(), &request(V1)).await;

    let Err(PipelineError::Conflict { current }) = result else {
        panic!("expected a conflict, got {result:?}");
    };
    assert_eq!(
        (
            current,
            cluster.backend.put_revision_calls(),
            cluster.backend.stored_revisions(&package()).len()
        ),
        (Seq::from(2), 2, 0)
    );
}

#[tokio::test]
async fn the_rerun_checks_against_a_revision_pushed_concurrently() {
    let cluster = Cluster::new();
    cluster
        .backend
        .interleave_before_put(revision_write(&package(), &orders_set(V1)));

    let result = cluster.push(&orders_team(), &request(V1_BREAKING)).await;

    let Err(PipelineError::Breaking(changes)) = result else {
        panic!("expected breaking changes, got {result:?}");
    };
    assert_eq!(changes.as_slice(), [type_change()]);
}

#[tokio::test]
async fn a_backend_failure_is_reported_as_such() {
    let cluster = Cluster::new();
    cluster.backend.fail_contracts_reads(1);

    let result = cluster.push(&orders_team(), &request(V1)).await;

    assert!(
        matches!(
            result,
            Err(PipelineError::Backend(BackendError::NotExecuted { .. }))
        ),
        "expected a Backend error, got {result:?}"
    );
}

// Warnings.

#[tokio::test]
async fn an_accepted_push_returns_its_warnings() {
    let body = format!(
        "syntax = \"proto3\";\npackage acme.orders.v1;\nimport \"ostrel/options.proto\";\nimport \"{VALIDATE_FILE}\";\n\
         message M {{ string id = 1 [(buf.validate.field).string.prefix = \"o-\"]; }}\n\
         service Orders {{ rpc Create(M) returns (M) {{ option (ostrel.op) = {{ max_redeliveries: 2 }}; }} }}"
    );
    let set = pool_of(&[(VALIDATE_FILE, VALIDATE_PROTO), (ORDERS_FILE, &body)]).encode_to_vec();
    let cluster = Cluster::new();

    let report = cluster
        .push(
            &orders_team(),
            &PushRequest {
                package: "acme.orders.v1".to_owned(),
                descriptor_set: Bytes::from(set),
                mode: PushMode::Normal,
            },
        )
        .await
        .unwrap();

    assert_eq!(
        report
            .checked
            .warnings
            .iter()
            .map(|warning| match warning {
                PushWarning::Semantic(violation) =>
                    (violation.rule.code().to_owned(), violation.path.to_string()),
                PushWarning::ValidateRuleIgnored(ignored) =>
                    (ignored.rule.clone(), ignored.path.to_string()),
            })
            .collect::<Vec<_>>(),
        [
            (
                "REDELIVERIES_ALO_ONLY".to_owned(),
                "acme.orders.v1.Orders/Create#ostrel.op.max_redeliveries".to_owned()
            ),
            ("string.prefix".to_owned(), "acme.orders.v1.M.id".to_owned()),
        ]
    );
}

/// The cluster of the tests plus a Listener that takes callers nobody identified and a cluster quota named
/// `per-sku`, which covers every op of the package.
fn open_cluster(quota_glob: &str) -> ClusterConfig {
    let edge = "  - name: edge\n    kind: http\n    bind: 0.0.0.0:7702\n    expose: [open]\n    require_client_auth: false\n";
    let yaml = CLUSTER_YAML.replace("registry:\n", &format!("{edge}registry:\n"));
    ClusterConfig::from_yaml(&format!(
        "{yaml}quotas:\n  - name: per-sku\n    ops: [\"{quota_glob}\"]\n    kind: rate\n    key: \"'all'\"\n    rate_per_second: 5\n    burst: 5\n"
    ))
    .expect("test config parses")
}

/// [`open_cluster`] whose `edge` Listener requires client auth and whose cluster quota covers no op of the
/// package, so the contract of [`OPEN_OP_WITH_QUOTAS`] warns of nothing there.
fn closed_cluster() -> ClusterConfig {
    let edge = "  - name: edge\n    kind: http\n    bind: 0.0.0.0:7702\n    expose: [open]\n";
    let yaml = CLUSTER_YAML.replace("registry:\n", &format!("{edge}registry:\n"));
    ClusterConfig::from_yaml(&format!(
        "{yaml}quotas:\n  - name: per-sku\n    ops: [\"nothing.*\"]\n    kind: rate\n    key: \"'all'\"\n    rate_per_second: 5\n    burst: 5\n"
    ))
    .expect("test config parses")
}

const OPEN_OP_WITH_QUOTAS: &str = r#"
message M {}
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = {
      expose: "open"
      quotas { name: "per-sku" kind: RATE key: "client.id" rate_per_second: 1 burst: 1 }
      quotas { name: "per-tenant" kind: RATE key: "tenant" rate_per_second: 1 burst: 1 }
    };
  }
}
"#;

fn with_options_import(body: &str) -> String {
    format!(
        "syntax = \"proto3\";\npackage acme.orders.v1;\nimport \"ostrel/options.proto\";\n{body}"
    )
}

fn semantic_warnings(report: &CheckReport) -> Vec<(String, String)> {
    report
        .warnings
        .iter()
        .map(|warning| match warning {
            PushWarning::Semantic(violation) => {
                (violation.rule.code().to_owned(), violation.message.clone())
            }
            PushWarning::ValidateRuleIgnored(ignored) => (ignored.rule.clone(), String::new()),
        })
        .collect()
}

fn pushed_set(body: &str) -> PushRequest {
    PushRequest {
        package: "acme.orders.v1".to_owned(),
        descriptor_set: Bytes::from(
            pool_of(&[(ORDERS_FILE, &with_options_import(body))]).encode_to_vec(),
        ),
        mode: PushMode::Normal,
    }
}

fn expected_quota_warnings() -> Vec<(String, String)> {
    vec![
        (
            "QUOTA_KEY_ANONYMOUS".to_owned(),
            "quota `per-sku` is keyed by who calls: its key is empty for a caller that no client identified and whose user token gives no attribute the key reads, so the quota is left out of that caller's calls; listener `edge` serves label `open` with `require_client_auth: false`".to_owned(),
        ),
        (
            "QUOTA_KEY_ANONYMOUS".to_owned(),
            "quota `per-tenant` is keyed by who calls: its key is empty for a caller that no client identified and whose user token gives no attribute the key reads, so the quota is left out of that caller's calls; listener `edge` serves label `open` with `require_client_auth: false`".to_owned(),
        ),
        (
            "QUOTA_NAME_CLUSTER".to_owned(),
            "quota `per-sku` has the name of cluster quota `per-sku`, whose op glob `acme.*` covers this op, so every call to the op ends `REJECTED/POLICY_INVALID`".to_owned(),
        ),
    ]
}

#[tokio::test]
async fn a_push_whose_quotas_a_caller_nobody_identified_or_a_cluster_quota_defeats_is_accepted_with_the_warnings()
 {
    let cluster = Cluster::of(&open_cluster("acme.*"));

    let report = cluster
        .push(&orders_team(), &pushed_set(OPEN_OP_WITH_QUOTAS))
        .await
        .unwrap();

    assert_eq!(
        semantic_warnings(&report.checked),
        expected_quota_warnings()
    );
    assert_eq!(report.revision, RevisionNumber::FIRST);
    assert!(matches!(report.change, RevisionChange::Written { .. }));
}

#[tokio::test]
async fn the_revision_a_warned_push_wrote_is_the_one_the_same_contract_writes_where_it_warns_of_nothing()
 {
    let warns = Cluster::of(&open_cluster("acme.*"));
    let quiet = Cluster::of(&closed_cluster());
    let package = ContractPackage::try_from("acme.orders.v1").unwrap();

    let warned_report = warns
        .push(&orders_team(), &pushed_set(OPEN_OP_WITH_QUOTAS))
        .await
        .unwrap();
    let quiet_report = quiet
        .push(&orders_team(), &pushed_set(OPEN_OP_WITH_QUOTAS))
        .await
        .unwrap();

    assert_eq!(
        semantic_warnings(&warned_report.checked),
        expected_quota_warnings()
    );
    assert_eq!(semantic_warnings(&quiet_report.checked), []);
    assert_eq!(
        warns.backend.stored_revision_writes(&package),
        quiet.backend.stored_revision_writes(&package)
    );
    assert_eq!(warns.backend.stored_revision_writes(&package).len(), 1);
    assert_eq!(warns.backend.put_revision_calls(), 1);

    let again = warns
        .push(&orders_team(), &pushed_set(OPEN_OP_WITH_QUOTAS))
        .await
        .unwrap();

    assert_eq!(again.change, RevisionChange::Unchanged);
    assert_eq!(again.revision, warned_report.revision);
    assert_eq!(
        semantic_warnings(&again.checked),
        expected_quota_warnings(),
        "a push of what is already the latest revision warns again"
    );
}

#[tokio::test]
async fn a_contract_check_answers_the_same_warnings_as_the_push() {
    let cluster = Cluster::of(&open_cluster("acme.*"));

    let report = cluster
        .check(&orders_team(), &pushed_set(OPEN_OP_WITH_QUOTAS))
        .await
        .unwrap();

    assert_eq!(semantic_warnings(&report), expected_quota_warnings());
}

#[tokio::test]
async fn a_cluster_quota_whose_glob_does_not_cover_the_op_leaves_only_the_anonymous_warnings() {
    let cluster = Cluster::of(&open_cluster("acme.billing.*"));

    let report = cluster
        .check(&orders_team(), &pushed_set(OPEN_OP_WITH_QUOTAS))
        .await
        .unwrap();

    assert_eq!(
        semantic_warnings(&report),
        expected_quota_warnings()[..2].to_vec()
    );
}

#[tokio::test]
async fn an_ignored_validate_rule_of_a_message_two_ops_share_is_warned_once() {
    let body = format!(
        "syntax = \"proto3\";\npackage acme.orders.v1;\nimport \"{VALIDATE_FILE}\";\n\
         message M {{ string id = 1 [(buf.validate.field).string.prefix = \"o-\"]; }}\n\
         service Orders {{ rpc Create(M) returns (M); rpc Update(M) returns (M); }}"
    );
    let set = pool_of(&[(VALIDATE_FILE, VALIDATE_PROTO), (ORDERS_FILE, &body)]).encode_to_vec();

    let report = Cluster::new()
        .check(
            &orders_team(),
            &PushRequest {
                package: "acme.orders.v1".to_owned(),
                descriptor_set: Bytes::from(set),
                mode: PushMode::Normal,
            },
        )
        .await
        .unwrap();

    assert_eq!(
        report.warnings,
        [PushWarning::ValidateRuleIgnored(IgnoredValidateRule {
            path: ElementPath::literal("acme.orders.v1.M.id"),
            rule: "string.prefix".to_owned(),
        })]
    );
}

#[test]
fn pipeline_error_messages_name_the_step_that_failed() {
    assert_eq!(
        [
            PipelineError::Conflict {
                current: Seq::from(4),
            }
            .to_string(),
            PipelineError::Ownership(OwnershipError::AdminOnly {
                package: "globex.v1".to_owned(),
            })
            .to_string(),
        ],
        [
            "another push changed the contracts twice while this one ran (change sequence 4); push again",
            "ownership: no registry.ownership prefix matches globex.v1, so only an admin may push it",
        ]
    );
}

const OWNERSHIP_OPENS_AT_MICROS: i64 = 1_893_456_000_000_000;

fn ownership_opening_in_2030() -> ClusterConfig {
    ClusterConfig::from_yaml(&CLUSTER_YAML.replace(
        "'team-orders' in control.groups",
        "now >= timestamp('2030-01-01T00:00:00Z')",
    ))
    .expect("the test config parses")
}

#[tokio::test]
async fn an_ownership_rule_reads_the_wall_time_of_the_clock_the_pipeline_was_given() {
    let config = ownership_opening_in_2030();
    let opens = Ts::try_from(OWNERSHIP_OPENS_AT_MICROS).expect("the instant is valid");
    let clock = Arc::new(ManualClock::new(
        Ts::try_from(OWNERSHIP_OPENS_AT_MICROS - 1).expect("the instant is valid"),
    ));
    let cluster = Cluster {
        backend: FakeBackend::new(),
        revisions: LatestRevisions::new(rules_of(&config)),
        pipeline: ContractPipeline::new(
            rules_of(&config),
            &config.registry.ownership,
            Arc::clone(&clock) as Arc<dyn Clock>,
        )
        .expect("test ownership rules compile"),
    };

    let a_microsecond_short = cluster.check(&orders_team(), &request(V1)).await;
    clock
        .advance(Duration::from_micros(1))
        .expect("the test clock stays in range");
    let at_the_instant = cluster.check(&orders_team(), &request(V1)).await;

    assert_eq!(clock.now(), opens);
    assert!(
        matches!(
            &a_microsecond_short,
            Err(PipelineError::Ownership(OwnershipError::NotOwner { package, prefix }))
                if package == "acme.orders.v1" && prefix == "acme.orders."
        ),
        "a microsecond before the rule opens the push is refused as not owned: {a_microsecond_short:?}"
    );
    assert!(
        at_the_instant.is_ok(),
        "at the instant the rule opens the push is let through: {at_the_instant:?}"
    );
}

fn forwarding_op(forward_token: bool, extra: &str) -> String {
    format!(
        "message M {{}}\nservice Orders {{\n  rpc Create(M) returns (M) {{ option (ostrel.op) = {{ forward_token: {forward_token} }}; }}\n  {extra}\n}}\n"
    )
}

const ANOTHER_OP: &str = "rpc Cancel(M) returns (M) {}";

const FORWARD_TOKEN_UNENCRYPTED_WARNING: &str = "`forward_token` keeps the user token of each call unencrypted in the Backend until the call ends, because the cluster has no `crypto.payload_encryption` provider";

fn unencrypted_warnings(report: &CheckReport) -> Vec<String> {
    semantic_warnings(report)
        .into_iter()
        .filter(|(code, _)| code == "FORWARD_TOKEN_UNENCRYPTED")
        .map(|(_, message)| message)
        .collect()
}

#[tokio::test]
async fn a_push_that_makes_an_op_forward_its_token_with_no_provider_warns_of_it() {
    let cluster = Cluster::new();

    let report = cluster
        .push(&orders_team(), &pushed_set(&forwarding_op(true, "")))
        .await
        .unwrap();

    assert_eq!(
        unencrypted_warnings(&report.checked),
        [FORWARD_TOKEN_UNENCRYPTED_WARNING]
    );
}

#[tokio::test]
async fn a_push_that_makes_an_op_forward_its_token_with_a_provider_warns_of_nothing() {
    let cluster = Cluster::encrypting();

    let report = cluster
        .push(&orders_team(), &pushed_set(&forwarding_op(true, "")))
        .await
        .unwrap();

    assert_eq!(unencrypted_warnings(&report.checked), Vec::<String>::new());
}

#[tokio::test]
async fn a_push_that_leaves_an_op_forwarding_its_token_does_not_warn_of_it_again() {
    let cluster = Cluster::new();
    cluster
        .push(&orders_team(), &pushed_set(&forwarding_op(true, "")))
        .await
        .unwrap();

    let report = cluster
        .push(
            &orders_team(),
            &pushed_set(&forwarding_op(true, ANOTHER_OP)),
        )
        .await
        .unwrap();

    assert_eq!(report.checked.previous, Some(RevisionNumber::FIRST));
    assert_eq!(unencrypted_warnings(&report.checked), Vec::<String>::new());
}

#[tokio::test]
async fn a_push_that_newly_makes_an_op_forward_its_token_warns_of_it() {
    let cluster = Cluster::new();
    cluster
        .push(&orders_team(), &pushed_set(&forwarding_op(false, "")))
        .await
        .unwrap();

    let report = cluster
        .push(&orders_team(), &pushed_set(&forwarding_op(true, "")))
        .await
        .unwrap();

    assert_eq!(report.checked.previous, Some(RevisionNumber::FIRST));
    assert_eq!(
        unencrypted_warnings(&report.checked),
        [FORWARD_TOKEN_UNENCRYPTED_WARNING]
    );
}

#[tokio::test]
async fn a_push_that_adds_an_op_forwarding_its_token_warns_of_it_beside_an_op_that_already_did() {
    let cluster = Cluster::new();
    cluster
        .push(&orders_team(), &pushed_set(&forwarding_op(true, "")))
        .await
        .unwrap();
    let both = forwarding_op(
        true,
        "rpc Cancel(M) returns (M) { option (ostrel.op) = { forward_token: true }; }",
    );

    let report = cluster
        .push(&orders_team(), &pushed_set(&both))
        .await
        .unwrap();

    assert_eq!(
        unencrypted_warnings(&report.checked),
        [FORWARD_TOKEN_UNENCRYPTED_WARNING]
    );
}

fn forwarding_create_with_timeout(timeout: &str) -> String {
    format!(
        "message M {{}}\nservice Orders {{\n  rpc Create(M) returns (M) {{ option (ostrel.op) = {{ forward_token: true timeout: \"{timeout}\" }}; }}\n}}\n"
    )
}

/// A cluster whose node loads revisions under a cap of one minute on `timeout` that the pipeline it pushes
/// through does not apply, so that a revision can be written whose op the node holds as invalid.
fn cluster_that_holds_a_slow_op_as_invalid() -> Cluster {
    let capped = ClusterConfig::from_yaml(&format!("{CLUSTER_YAML}caps:\n  max_timeout: 1m\n"))
        .expect("test config parses");
    Cluster {
        backend: FakeBackend::new(),
        revisions: LatestRevisions::new(rules_of(&capped)),
        pipeline: pipeline(),
    }
}

#[tokio::test]
async fn a_push_that_makes_an_op_valid_that_forwarded_its_token_while_invalid_warns_of_it() {
    let cluster = cluster_that_holds_a_slow_op_as_invalid();
    cluster
        .push(
            &orders_team(),
            &pushed_set(&forwarding_create_with_timeout("2m")),
        )
        .await
        .unwrap();
    assert_eq!(
        cluster.revisions.invalid_op_count(),
        1,
        "the op was written and is held as invalid"
    );
    assert_eq!(
        cluster.revisions.unencrypted_token_forwarders(),
        Vec::<OpId>::new(),
        "the node warned of nothing at startup for an op that is not valid"
    );

    let report = cluster
        .push(
            &orders_team(),
            &pushed_set(&forwarding_create_with_timeout("30s")),
        )
        .await
        .unwrap();

    assert_eq!(
        unencrypted_warnings(&report.checked),
        [FORWARD_TOKEN_UNENCRYPTED_WARNING]
    );
}

#[tokio::test]
async fn an_op_whose_name_starts_a_longer_one_does_not_silence_the_warning_of_the_longer_one() {
    let cluster = Cluster::new();
    cluster
        .push(&orders_team(), &pushed_set(&forwarding_op(true, "")))
        .await
        .unwrap();
    let both = forwarding_op(
        true,
        "rpc CreateMany(M) returns (M) { option (ostrel.op) = { forward_token: true }; }",
    );

    let report = cluster
        .push(&orders_team(), &pushed_set(&both))
        .await
        .unwrap();

    let warned_of = semantic_warnings(&report.checked)
        .into_iter()
        .filter(|(code, _)| code == "FORWARD_TOKEN_UNENCRYPTED")
        .count();
    assert_eq!(warned_of, 1);
}
