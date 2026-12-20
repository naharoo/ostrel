use ostrel_config::{AuthzDefaults, CapsConfig, OpPolicyDefaults};
use prost_reflect::DescriptorPool;
use prost_reflect::prost::DecodeError;

use super::*;
use crate::contract_descriptor::test_support::{ORDERS_FILE, op, orders_pool, package, pool_of};
use crate::contract_descriptor::{ElementPath, read_op_options, read_service_defaults};
use crate::schema_validation::test_support::{VALIDATE_FILE, VALIDATE_PROTO};
use crate::schema_validation::{ValidateRuleError, ValidateRuleErrorKind};

fn cluster_policy() -> ClusterPolicy {
    ClusterPolicy::new(
        &OpPolicyDefaults::default(),
        &AuthzDefaults::default(),
        &[],
        &CapsConfig::default(),
    )
    .expect("the default cluster policy is valid")
}

fn read(pool: &DescriptorPool) -> ContractOps {
    read_contract_ops(pool, &package(), &cluster_policy())
}

fn ids(ops: &ContractOps) -> Vec<String> {
    ops.ops.iter().map(|op| op.id().to_string()).collect()
}

/// The error of decoding the string `abc` as a dynamic `ostrel.OpOptions` message, which is what the options of
/// the vendored `string` extensions below decode to.
fn undecodable_abc() -> DecodeError {
    use ostrel_gateway_proto::ostrel::FILE_DESCRIPTOR_SET;
    use prost_reflect::DynamicMessage;
    let ostrel = DescriptorPool::decode(FILE_DESCRIPTOR_SET).unwrap();
    DynamicMessage::decode(
        ostrel.get_message_by_name("ostrel.OpOptions").unwrap(),
        b"abc".as_slice(),
    )
    .unwrap_err()
}

#[test]
fn reads_every_op_of_the_package_services_in_declaration_order() {
    let pool = orders_pool(
        r"
message M {}
service Orders { rpc Create(M) returns (M); rpc Cancel(M) returns (M); }
service Admin { rpc Purge(M) returns (M); }
",
    );

    let ops = read(&pool);

    assert_eq!(
        (ids(&ops), ops.failed.len(), ops.errors),
        (
            vec![
                "acme.orders.v1.Orders/Create".to_owned(),
                "acme.orders.v1.Orders/Cancel".to_owned(),
                "acme.orders.v1.Admin/Purge".to_owned(),
            ],
            0,
            vec![]
        )
    );
}

#[test]
fn each_op_carries_its_method_and_its_effective_op_policy() {
    let pool = orders_pool(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { timeout: "20s" };
  rpc Create(M) returns (M) { option (ostrel.op) = { dispatch: BROADCAST }; }
}
"#,
    );
    let service = pool.get_service_by_name("acme.orders.v1.Orders").unwrap();
    let method = service.methods().next().unwrap();
    let expected = cluster_policy()
        .resolve(
            &op("acme.orders.v1.Orders/Create"),
            Some(&read_service_defaults(&service).unwrap()),
            Some(&read_op_options(&method).unwrap()),
        )
        .unwrap();

    let ops = read(&pool);
    let created = &ops.ops[0];

    assert_eq!(
        (
            created.id(),
            created.method(),
            created.policy(),
            created.request_schema().message().full_name(),
            created.response_schema().message().full_name(),
        ),
        (
            &op("acme.orders.v1.Orders/Create"),
            &method,
            &expected,
            "acme.orders.v1.M",
            "acme.orders.v1.M",
        )
    );
}

#[test]
fn services_of_dependency_packages_are_not_ops() {
    let pool = pool_of(&[
        (
            "acme/common/v1/common.proto",
            "syntax = \"proto3\";\npackage acme.common.v1;\nmessage M {}\nservice Common { rpc Ping(M) returns (M); }",
        ),
        (
            ORDERS_FILE,
            "syntax = \"proto3\";\npackage acme.orders.v1;\nimport \"acme/common/v1/common.proto\";\n\
             service Orders { rpc Create(acme.common.v1.M) returns (acme.common.v1.M); }",
        ),
    ]);

    assert_eq!(ids(&read(&pool)), ["acme.orders.v1.Orders/Create"]);
}

fn vendored_string_options(service_option: &str, op_option: &str) -> DescriptorPool {
    pool_of(&[
        (
            "vendored/options.proto",
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
extend google.protobuf.MethodOptions { string op = 50100; }
extend google.protobuf.ServiceOptions { string defaults = 50101; }
"#,
        ),
        (
            ORDERS_FILE,
            &format!(
                r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {{}}
service Orders {{
  {service_option}
  rpc Create(M) returns (M) {{ {op_option} }}
  rpc Cancel(M) returns (M);
}}
"#
            ),
        ),
    ])
}

#[test]
fn op_options_that_do_not_decode_fail_their_op_only() {
    let pool = vendored_string_options("", r#"option (vendored.op) = "abc";"#);

    let ops = read(&pool);
    let expected = OptionsError::Undecodable {
        path: ElementPath::literal("acme.orders.v1.Orders/Create"),
        source: undecodable_abc(),
    };

    assert_eq!(
        (
            ids(&ops),
            ops.failed
                .iter()
                .map(|failed| (failed.id.to_string(), failed.errors.clone()))
                .collect::<Vec<_>>(),
            ops.errors,
        ),
        (
            vec!["acme.orders.v1.Orders/Cancel".to_owned()],
            vec![(
                "acme.orders.v1.Orders/Create".to_owned(),
                vec![expected.clone()]
            )],
            vec![expected],
        )
    );
}

#[test]
fn service_defaults_that_do_not_decode_fail_every_op_of_the_service_and_are_reported_once() {
    let pool = vendored_string_options(r#"option (vendored.defaults) = "abc";"#, "");

    let ops = read(&pool);
    let expected = OptionsError::Undecodable {
        path: ElementPath::literal("acme.orders.v1.Orders"),
        source: undecodable_abc(),
    };

    assert_eq!(
        (
            ids(&ops),
            ops.failed
                .iter()
                .map(|failed| (failed.id.to_string(), failed.errors.clone()))
                .collect::<Vec<_>>(),
            ops.errors,
        ),
        (
            vec![],
            vec![
                (
                    "acme.orders.v1.Orders/Create".to_owned(),
                    vec![expected.clone()]
                ),
                (
                    "acme.orders.v1.Orders/Cancel".to_owned(),
                    vec![expected.clone()]
                ),
            ],
            vec![expected],
        )
    );
}

#[test]
fn unknown_fields_inside_the_options_are_errors_at_their_option_paths() {
    let pool = pool_of(&[
        (
            "vendored/options.proto",
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
message Retry { optional uint32 max_attempts = 1; optional bool extra = 9; }
message Op { Retry retry = 7; optional string extra = 99; }
extend google.protobuf.MethodOptions { Op op = 50100; }
extend google.protobuf.ServiceOptions { Op defaults = 50101; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders {
  option (vendored.defaults) = { extra: "x" };
  rpc Create(M) returns (M) { option (vendored.op) = { retry: { extra: true } }; }
}
"#,
        ),
    ]);

    assert_eq!(
        read(&pool).errors,
        [
            OptionsError::UnknownField {
                path: ElementPath::literal("acme.orders.v1.Orders#ostrel.service_defaults.99"),
            },
            OptionsError::UnknownField {
                path: ElementPath::literal("acme.orders.v1.Orders/Create#ostrel.op.retry.9"),
            },
        ]
    );
}

#[test]
fn options_that_do_not_resolve_to_an_op_policy_are_errors_of_their_op() {
    let pool = orders_pool(
        r#"
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { timeout: "soon" }; } }
"#,
    );
    let method = pool
        .get_service_by_name("acme.orders.v1.Orders")
        .unwrap()
        .methods()
        .next()
        .unwrap();
    let invalid = cluster_policy()
        .resolve(
            &op("acme.orders.v1.Orders/Create"),
            None,
            Some(&read_op_options(&method).unwrap()),
        )
        .unwrap_err();

    assert_eq!(
        read(&pool).errors,
        [OptionsError::Invalid {
            op: op("acme.orders.v1.Orders/Create"),
            source: invalid,
        }]
    );
}

#[test]
fn validate_rules_that_cannot_be_enforced_fail_every_op_using_the_message_and_are_reported_once() {
    let pool = pool_of(&[
        (VALIDATE_FILE, VALIDATE_PROTO),
        (
            ORDERS_FILE,
            &format!(
                "syntax = \"proto3\";\npackage acme.orders.v1;\nimport \"{VALIDATE_FILE}\";\n\
                 message Req {{ int64 id = 1 [(buf.validate.field).string.min_len = 1]; }}\n\
                 message Res {{}}\n\
                 service Orders {{ rpc Create(Req) returns (Res); rpc Update(Res) returns (Req); }}"
            ),
        ),
    ]);
    let expected = OptionsError::ValidateRule(ValidateRuleError {
        path: ElementPath::literal("acme.orders.v1.Req.id"),
        kind: ValidateRuleErrorKind::RulesForAnotherType {
            rules: "string".to_owned(),
            field_type: "int64".to_owned(),
        },
    });

    let ops = read(&pool);

    assert_eq!((ops.failed.len(), ops.errors), (2, vec![expected]));
}

#[test]
fn options_error_messages_name_where_the_problem_is() {
    assert_eq!(
        OptionsError::UnknownField {
            path: ElementPath::literal("a.v1.S/M#ostrel.op.retry.9"),
        }
        .to_string(),
        "a.v1.S/M#ostrel.op.retry.9: the field is unknown to Ostrel's ostrel/options.proto"
    );
}

#[test]
fn a_cluster_default_of_retry_attempts_reaches_a_unary_op_and_never_a_streaming_one() {
    let pool = orders_pool(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc Watch(M) returns (stream M);
  rpc Upload(stream M) returns (M);
  rpc Chat(stream M) returns (stream M);
}
",
    );
    let policy = ClusterPolicy::new(
        &OpPolicyDefaults {
            retry: ostrel_config::RetryDefaults {
                max_attempts: Some(3),
                ..Default::default()
            },
            ..OpPolicyDefaults::default()
        },
        &AuthzDefaults::default(),
        &[],
        &CapsConfig::default(),
    )
    .expect("the cluster policy is valid");

    let ops = read_contract_ops(&pool, &package(), &policy);

    assert_eq!(
        ops.ops
            .iter()
            .map(|op| (op.id().to_string(), op.policy().retry.max_attempts.value))
            .collect::<Vec<_>>(),
        [
            ("acme.orders.v1.Orders/Create".to_owned(), 3),
            ("acme.orders.v1.Orders/Watch".to_owned(), 1),
            ("acme.orders.v1.Orders/Upload".to_owned(), 1),
            ("acme.orders.v1.Orders/Chat".to_owned(), 1),
        ]
    );
}
