use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::Seq;
use ostrel_gateway_proto::identifiers::{ContractPackage, GroupName};
use prost_reflect::prost::DecodeError;
use prost_reflect::{DescriptorPool, DynamicMessage};

use super::*;
use crate::breaking_changes::{BreakingChangeKind, FieldType, ScalarType};
use crate::contract_descriptor::ElementPath;
use crate::contract_descriptor::test_support::{ORDERS_FILE, orders_pool, package, pool_of};
use crate::contract_ops::{OptionsError, read_contract_ops};
use crate::latest_revisions::LatestRevisions;
use crate::pipeline::test_support::{
    V1, V1_BREAKING, acme_team, admin, orders_team, pipeline, request, rules, stranger,
};
use crate::pipeline::{
    ContractPipeline, ControlPrincipal, LinkError, NamingError, NamingErrors, OptionsErrors,
    OwnershipError, PipelineError, PushMode, PushRequest, PushWarning,
};
use crate::schema_validation::test_support::{VALIDATE_FILE, VALIDATE_PROTO};
use crate::schema_validation::{IgnoredValidateRule, ValidateRuleError, ValidateRuleErrorKind};
use crate::semantic_rules::{SemanticRule, SemanticViolation};
use crate::test_backend::FakeBackend;

const PACKAGE: &str = "acme.orders.v1";
const CREATE: &str = "acme.orders.v1.Orders/Create";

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

    async fn check(&self, principal: &ControlPrincipal, request: &PushRequest) -> PipelineError {
        self.pipeline
            .check(&self.backend, &self.revisions, principal, request)
            .await
            .expect_err("the check is rejected")
    }

    async fn pushed(&self, body: &str) {
        self.pipeline
            .push(&self.backend, &self.revisions, &admin(), &request(body))
            .await
            .expect("the setup push succeeds");
    }
}

fn problem(path: &str, code: &'static str, message: &str) -> ContractProblem {
    ContractProblem {
        path: path.to_owned(),
        code,
        message: message.to_owned(),
    }
}

fn path(text: &str) -> ElementPath {
    ElementPath::literal(text)
}

fn undecodable() -> DecodeError {
    let ostrel = DescriptorPool::decode(ostrel_gateway_proto::ostrel::FILE_DESCRIPTOR_SET).unwrap();
    DynamicMessage::decode(
        ostrel.get_message_by_name("ostrel.OpOptions").unwrap(),
        b"abc".as_slice(),
    )
    .unwrap_err()
}

// Parse and link.

#[tokio::test]
async fn a_descriptor_set_that_does_not_decode_is_a_rejection_at_the_requested_package() {
    let garbage = PushRequest {
        package: "globex.v1".to_owned(),
        descriptor_set: Bytes::from_static(b"not a descriptor set"),
        mode: PushMode::Normal,
    };

    let error = Cluster::new().check(&stranger(), &garbage).await;

    assert_eq!(
        (error.kind(), error.problems("globex.v1")),
        (
            PipelineErrorKind::Rejected,
            vec![problem(
                "globex.v1",
                "DESCRIPTOR_SET_INVALID",
                "the descriptor set is not valid: descriptor set does not decode as a \
                 google.protobuf.FileDescriptorSet",
            )]
        )
    );
}

#[test]
fn a_descriptor_set_that_does_not_link_is_descriptor_set_unlinkable() {
    let error = PipelineError::Link(LinkError::Unlinkable {
        reason: "import missing".to_owned(),
    });

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Rejected,
            vec![problem(
                PACKAGE,
                "DESCRIPTOR_SET_UNLINKABLE",
                "the descriptor set does not link: import missing",
            )]
        )
    );
}

#[test]
fn a_package_missing_from_the_set_is_package_not_in_set() {
    let error = PipelineError::Link(LinkError::PackageNotInSet {
        package: "acme.billing.v1".to_owned(),
    });

    assert_eq!(
        (error.kind(), error.problems("acme.billing.v1")),
        (
            PipelineErrorKind::Rejected,
            vec![problem(
                "acme.billing.v1",
                "PACKAGE_NOT_IN_SET",
                "no file of the descriptor set has package acme.billing.v1",
            )]
        )
    );
}

// Ownership.

#[tokio::test]
async fn a_principal_whose_ownership_rule_denies_is_denied_with_not_owner() {
    let error = Cluster::new().check(&acme_team(), &request(V1)).await;

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Denied,
            vec![problem(
                PACKAGE,
                "NOT_OWNER",
                "the registry.ownership rule of prefix `acme.orders.` does not allow pushing acme.orders.v1",
            )]
        )
    );
}

#[test]
fn a_package_no_prefix_matches_is_denied_with_admin_only() {
    let error = PipelineError::Ownership(OwnershipError::AdminOnly {
        package: "globex.v1".to_owned(),
    });

    assert_eq!(
        (error.kind(), error.problems("globex.v1")),
        (
            PipelineErrorKind::Denied,
            vec![problem(
                "globex.v1",
                "ADMIN_ONLY",
                "no registry.ownership prefix matches globex.v1, so only an admin may push it",
            )]
        )
    );
}

#[test]
fn force_by_a_non_admin_is_denied_with_force_requires_admin() {
    let error = PipelineError::Ownership(OwnershipError::ForceRequiresAdmin {
        subject: "olga".to_owned(),
    });

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Denied,
            vec![problem(
                PACKAGE,
                "FORCE_REQUIRES_ADMIN",
                "olga is not an admin, and only an admin may force a push",
            )]
        )
    );
}

// Naming.

#[test]
fn naming_errors_are_listed_in_order_with_their_own_codes() {
    let version = "acme.orders".parse::<ContractPackage>().unwrap_err();
    let group = "Bad!".parse::<GroupName>().unwrap_err();
    let error = PipelineError::Naming(
        NamingErrors::new(vec![
            NamingError::PackageVersion {
                package: "acme.orders".to_owned(),
                source: version.clone(),
            },
            NamingError::GroupName {
                path: path("acme.orders.Orders/Create#ostrel.op.group_selection.preferred"),
                text: "Bad!".to_owned(),
                source: group,
            },
            NamingError::DuplicateQuotaName {
                path: path("acme.orders.Orders/Create#ostrel.op.quotas"),
                name: "per-tenant".to_owned(),
            },
        ])
        .unwrap(),
    );

    assert_eq!(
        (error.kind(), error.problems("acme.orders")),
        (
            PipelineErrorKind::Rejected,
            vec![
                problem("acme.orders", "PACKAGE_VERSION", &version.to_string()),
                problem(
                    "acme.orders.Orders/Create#ostrel.op.group_selection.preferred",
                    "GROUP_NAME",
                    &format!("`Bad!` is not a group name: {group}"),
                ),
                problem(
                    "acme.orders.Orders/Create#ostrel.op.quotas",
                    "QUOTA_NAME_DUPLICATE",
                    "quota name `per-tenant` is used more than once",
                ),
            ]
        )
    );
}

// Options.

#[test]
fn options_errors_are_listed_in_order_with_their_own_codes() {
    let invalid = read_contract_ops(
        &orders_pool(
            r#"
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { timeout: "soon" }; } }
"#,
        ),
        &package(),
        rules().policy(),
    )
    .errors;
    let [OptionsError::Invalid { source, .. }] = invalid.as_slice() else {
        panic!("expected one invalid op, got {invalid:?}");
    };
    let invalid_message = source.to_string();
    let errors = invalid
        .iter()
        .cloned()
        .chain([
            OptionsError::Undecodable {
                path: path("acme.orders.v1.Orders"),
                source: undecodable(),
            },
            OptionsError::UnknownField {
                path: path("acme.orders.v1.Orders/Create#ostrel.op.retry.9"),
            },
            OptionsError::ValidateRule(ValidateRuleError {
                path: path("acme.orders.v1.M.id"),
                kind: ValidateRuleErrorKind::RulesForAnotherType {
                    rules: "string".to_owned(),
                    field_type: "int64".to_owned(),
                },
            }),
        ])
        .collect();
    let error = PipelineError::Options(OptionsErrors::new(errors).unwrap());

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Rejected,
            vec![
                problem(CREATE, "OPTIONS_INVALID", &invalid_message),
                problem(
                    "acme.orders.v1.Orders",
                    "OPTIONS_UNDECODABLE",
                    &format!("the Ostrel options do not decode: {}", undecodable()),
                ),
                problem(
                    "acme.orders.v1.Orders/Create#ostrel.op.retry.9",
                    "OPTIONS_UNKNOWN_FIELD",
                    "the field is unknown to Ostrel's ostrel/options.proto",
                ),
                problem(
                    "acme.orders.v1.M.id",
                    "VALIDATE_RULE_UNENFORCEABLE",
                    "buf.validate string rules on a int64 field",
                ),
            ]
        )
    );
}

// The semantic rules.

const BROADCAST_STREAM_REDELIVERED: &str = r"
message M {}
service Orders {
  rpc Create(M) returns (stream M) { option (ostrel.op) = { dispatch: BROADCAST max_redeliveries: 2 }; }
}
";

#[tokio::test]
async fn semantic_rule_errors_are_coded_by_their_rule_and_keep_their_warnings() {
    let error = Cluster::new()
        .check(&orders_team(), &request(BROADCAST_STREAM_REDELIVERED))
        .await;

    assert_eq!(
        (error.kind(), error.problems(PACKAGE), error.warnings()),
        (
            PipelineErrorKind::Rejected,
            vec![problem(
                "acme.orders.v1.Orders/Create#ostrel.op.dispatch",
                "BROADCAST_REQUIRES_UNARY",
                "`BROADCAST` dispatch requires the `REQUEST_RESPONSE` exchange pattern, not `REQUEST_STREAM`",
            )],
            vec![problem(
                "acme.orders.v1.Orders/Create#ostrel.op.max_redeliveries",
                "REDELIVERIES_ALO_ONLY",
                "`max_redeliveries` is ignored with `AT_MOST_ONCE` delivery",
            )],
        )
    );
}

#[test]
fn only_a_semantic_rejection_carries_warnings() {
    let error = PipelineError::Ownership(OwnershipError::AdminOnly {
        package: "globex.v1".to_owned(),
    });

    assert_eq!(error.warnings(), Vec::<ContractProblem>::new());
}

// CEL, caps and servability.

#[tokio::test]
async fn an_expression_that_does_not_compile_is_cel_invalid_at_its_option() {
    let body = r#"
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { authz: { call: "nope" } }; } }
"#;

    let error = Cluster::new().check(&orders_team(), &request(body)).await;

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Rejected,
            vec![problem(
                "acme.orders.v1.Orders/Create#ostrel.op.authz.call",
                "CEL_INVALID",
                "unknown variable `nope`",
            )]
        )
    );
}

#[tokio::test]
async fn each_value_above_a_cap_is_cap_exceeded_at_its_op() {
    let body = r#"
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { timeout: "5h" }; } }
"#;

    let error = Cluster::new().check(&orders_team(), &request(body)).await;

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Rejected,
            vec![
                problem(
                    CREATE,
                    "CAP_EXCEEDED",
                    "timeout = 5h (from op) exceeds caps.max_timeout = 4h",
                ),
                problem(
                    CREATE,
                    "CAP_EXCEEDED",
                    "attempt_timeout = unset, bounded by timeout = 5h (from op) exceeds caps.max_attempt_timeout = 4h",
                ),
            ]
        )
    );
}

#[tokio::test]
async fn a_label_no_listener_serves_is_not_servable_at_its_expose_option() {
    let body = r#"
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { expose: ["nowhere"] }; } }
"#;

    let error = Cluster::new().check(&orders_team(), &request(body)).await;

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Rejected,
            vec![problem(
                "acme.orders.v1.Orders/Create#ostrel.op.expose",
                "NOT_SERVABLE",
                "label `nowhere` is served by no listener",
            )]
        )
    );
}

// The breaking-change check and the write.

#[tokio::test]
async fn breaking_changes_are_coded_by_their_rule() {
    let cluster = Cluster::new();
    cluster.pushed(V1).await;
    let change = BreakingChangeKind::FieldTypeChanged {
        old: FieldType::Scalar(ScalarType::String),
        new: FieldType::Scalar(ScalarType::Int64),
    };

    let error = cluster.check(&orders_team(), &request(V1_BREAKING)).await;

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Rejected,
            vec![problem(
                "acme.orders.v1.Order.id",
                "FIELD_TYPE_CHANGED",
                &change.to_string(),
            )]
        )
    );
}

#[tokio::test]
async fn a_latest_revision_that_cannot_be_read_is_a_rejection_at_the_package() {
    let unreadable = r#"
message Order { string id = 1; }
message Created { string id = 1; }
service Orders { rpc Create(Order) returns (Created) { option (ostrel.op) = { timeout: "soon" }; } }
"#;
    let cluster = Cluster::new();
    cluster.backend.store(crate::test_backend::revision_write(
        &package(),
        &crate::pipeline::test_support::orders_set(unreadable),
    ));

    let error = cluster.check(&orders_team(), &request(V1)).await;
    let PipelineError::UnreadableLatest(unreadable) = &error else {
        panic!("expected an unreadable latest revision, got {error:?}");
    };

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Rejected,
            vec![problem(
                PACKAGE,
                "LATEST_REVISION_UNREADABLE",
                &format!("the latest revision cannot be compared with: {unreadable}"),
            )]
        )
    );
}

#[test]
fn a_second_concurrent_write_is_a_push_conflict() {
    let error = PipelineError::Conflict {
        current: Seq::from(4),
    };

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Conflict,
            vec![problem(
                PACKAGE,
                "PUSH_CONFLICT",
                "another push changed the contracts twice while this one ran (change sequence 4); push again",
            )]
        )
    );
}

#[tokio::test]
async fn a_backend_failure_that_may_be_retried_is_unavailable() {
    let cluster = Cluster::new();
    cluster.backend.fail_contracts_reads(1);

    let error = cluster.check(&orders_team(), &request(V1)).await;

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Unavailable,
            vec![problem(
                PACKAGE,
                "BACKEND_UNAVAILABLE",
                "backend: backend operation not executed",
            )]
        )
    );
}

#[test]
fn a_backend_failure_that_may_not_be_retried_is_internal() {
    let error = PipelineError::Backend(BackendError::Conflict {
        detail: "seq".to_owned(),
    });

    assert_eq!(
        (error.kind(), error.problems(PACKAGE)),
        (
            PipelineErrorKind::Internal,
            vec![problem(
                PACKAGE,
                "INTERNAL",
                "backend: backend conflict: seq"
            )]
        )
    );
}

// Warnings of an accepted check or push.

#[test]
fn a_semantic_warning_is_coded_by_its_rule() {
    let warning = PushWarning::Semantic(SemanticViolation {
        rule: SemanticRule::RedeliveriesAloOnly,
        path: path("acme.orders.v1.Orders/Create#ostrel.op.max_redeliveries"),
        message: "max_redeliveries applies only to AT_LEAST_ONCE".to_owned(),
    });

    assert_eq!(
        warning.problem(),
        problem(
            "acme.orders.v1.Orders/Create#ostrel.op.max_redeliveries",
            "REDELIVERIES_ALO_ONLY",
            "max_redeliveries applies only to AT_LEAST_ONCE",
        )
    );
}

#[test]
fn an_ignored_validate_rule_is_validate_rule_ignored() {
    let warning = PushWarning::ValidateRuleIgnored(IgnoredValidateRule {
        path: path("acme.orders.v1.M.id"),
        rule: "string.prefix".to_owned(),
    });

    assert_eq!(
        warning.problem(),
        problem(
            "acme.orders.v1.M.id",
            "VALIDATE_RULE_IGNORED",
            "buf.validate rule string.prefix is not enforced and is ignored",
        )
    );
}

#[tokio::test]
async fn an_accepted_check_lists_its_warnings_as_problems_in_report_order() {
    let body = format!(
        "syntax = \"proto3\";\npackage acme.orders.v1;\nimport \"ostrel/options.proto\";\nimport \"{VALIDATE_FILE}\";\n\
         message M {{ string id = 1 [(buf.validate.field).string.prefix = \"o-\"]; }}\n\
         service Orders {{ rpc Create(M) returns (M) {{ option (ostrel.op) = {{ max_redeliveries: 2 }}; }} }}"
    );
    let set = pool_of(&[(VALIDATE_FILE, VALIDATE_PROTO), (ORDERS_FILE, &body)]).encode_to_vec();
    let cluster = Cluster::new();

    let report = cluster
        .pipeline
        .check(
            &cluster.backend,
            &cluster.revisions,
            &orders_team(),
            &PushRequest {
                package: PACKAGE.to_owned(),
                descriptor_set: Bytes::from(set),
                mode: PushMode::Normal,
            },
        )
        .await
        .unwrap();

    assert_eq!(
        report
            .warning_problems()
            .iter()
            .map(|problem| (problem.path.as_str(), problem.code))
            .collect::<Vec<_>>(),
        [
            (
                "acme.orders.v1.Orders/Create#ostrel.op.max_redeliveries",
                "REDELIVERIES_ALO_ONLY"
            ),
            ("acme.orders.v1.M.id", "VALIDATE_RULE_IGNORED"),
        ]
    );
}
