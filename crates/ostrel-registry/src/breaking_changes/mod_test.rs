use std::collections::BTreeSet;
use std::fmt::Write as _;

use ostrel_config::OpPolicyDefaults;
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use proptest::prelude::*;

use super::*;
use crate::breaking_changes::test_support::{
    changes, cluster_policy, cluster_policy_with, contract, path,
};
use crate::contract_descriptor::test_support::{op, orders_pool, package, pool_of};

const CREATE: &str = "acme.orders.v1.Orders/Create";

fn change(at: &str, kind: BreakingChangeKind) -> BreakingChange {
    BreakingChange {
        path: path(at),
        kind,
    }
}

fn rules(old: &str, new: &str) -> Vec<BreakingRule> {
    changes(old, new).iter().map(BreakingChange::rule).collect()
}

// Every rule, end to end, with a minimal before/after pair.

#[test]
fn deleting_a_reachable_message_is_message_deleted() {
    assert_eq!(
        changes(
            "message Line {} message Order { Line line = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { reserved 1; reserved \"line\"; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![change(
            "acme.orders.v1.Line",
            BreakingChangeKind::MessageDeleted
        )]
    );
}

#[test]
fn deleting_a_field_reserving_only_its_number_is_field_deleted() {
    assert_eq!(
        rules(
            "message Order { string id = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { reserved 1; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::FieldDeleted]
    );
}

#[test]
fn deleting_a_field_reserving_only_its_name_is_field_deleted() {
    assert_eq!(
        rules(
            "message Order { string id = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { reserved \"id\"; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::FieldDeleted]
    );
}

#[test]
fn deleting_a_field_reserving_its_number_and_name_is_allowed() {
    assert_eq!(
        rules(
            "message Order { string id = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { reserved 1; reserved \"id\"; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        Vec::new()
    );
}

#[test]
fn deleting_a_field_is_field_deleted() {
    assert_eq!(
        rules(
            "message Order { string id = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order {} service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::FieldDeleted]
    );
}

#[test]
fn reusing_a_reserved_number_is_field_number_reused() {
    assert_eq!(
        rules(
            "message Order { reserved 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { string id = 1; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::FieldNumberReused]
    );
}

#[test]
fn changing_a_field_type_is_field_type_changed() {
    assert_eq!(
        rules(
            "message Order { string id = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { bytes id = 1; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::FieldTypeChanged]
    );
}

#[test]
fn changing_a_field_cardinality_is_field_cardinality_changed() {
    assert_eq!(
        rules(
            "message Order { string id = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { repeated string id = 1; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::FieldCardinalityChanged]
    );
}

#[test]
fn renaming_a_field_is_field_name_changed() {
    assert_eq!(
        rules(
            "message Order { string id = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { string key = 1; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::FieldNameChanged]
    );
}

#[test]
fn moving_a_field_into_a_oneof_is_field_oneof_changed() {
    assert_eq!(
        rules(
            "message Order { optional string id = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { oneof key { string id = 1; } } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::FieldOneofChanged]
    );
}

#[test]
fn deleting_a_reachable_enum_is_enum_deleted() {
    assert_eq!(
        changes(
            "enum State { STATE_UNSPECIFIED = 0; } message Order { State state = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "message Order { reserved 1; reserved \"state\"; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![change(
            "acme.orders.v1.State",
            BreakingChangeKind::EnumDeleted
        )]
    );
}

#[test]
fn deleting_an_enum_value_is_enum_value_deleted() {
    assert_eq!(
        rules(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; } message Order { State state = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "enum State { STATE_UNSPECIFIED = 0; } message Order { State state = 1; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::EnumValueDeleted]
    );
}

#[test]
fn renaming_an_enum_value_is_enum_value_changed() {
    assert_eq!(
        rules(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; } message Order { State state = 1; } service Orders { rpc Create(Order) returns (Order); }",
            "enum State { STATE_UNSPECIFIED = 0; STATE_ACTIVE = 1; } message Order { State state = 1; } service Orders { rpc Create(Order) returns (Order); }"
        ),
        vec![BreakingRule::EnumValueChanged]
    );
}

#[test]
fn changing_an_rpc_request_type_is_rpc_types_changed() {
    assert_eq!(
        changes(
            "message A {} message B {} service Orders { rpc Create(A) returns (A); }",
            "message A {} message B {} service Orders { rpc Create(B) returns (A); }"
        ),
        vec![change(
            CREATE,
            BreakingChangeKind::RpcTypesChanged {
                old_request: "acme.orders.v1.A".to_owned(),
                old_response: "acme.orders.v1.A".to_owned(),
                new_request: "acme.orders.v1.B".to_owned(),
                new_response: "acme.orders.v1.A".to_owned(),
            }
        )]
    );
}

#[test]
fn adding_a_stream_keyword_is_exchange_pattern_changed() {
    assert_eq!(
        changes(
            "message M {} service Orders { rpc Create(M) returns (M); }",
            "message M {} service Orders { rpc Create(stream M) returns (M); }"
        ),
        vec![change(
            CREATE,
            BreakingChangeKind::ExchangePatternChanged {
                old: ExchangePattern::RequestResponse,
                new: ExchangePattern::StreamRequest,
            }
        )]
    );
}

#[test]
fn switching_to_broadcast_is_dispatch_changed() {
    assert_eq!(
        changes(
            "message M {} service Orders { rpc Create(M) returns (M); }",
            "message M {} service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { dispatch: BROADCAST }; } }"
        ),
        vec![change(
            CREATE,
            BreakingChangeKind::DispatchChanged {
                old: Dispatch::Unicast,
                new: Dispatch::Broadcast,
            }
        )]
    );
}

#[test]
fn switching_through_the_service_defaults_is_dispatch_changed() {
    assert_eq!(
        rules(
            "message M {} service Orders { rpc Create(M) returns (M); }",
            "message M {} service Orders { option (ostrel.service_defaults) = { dispatch: BROADCAST }; rpc Create(M) returns (M); }"
        ),
        vec![BreakingRule::DispatchChanged]
    );
}

#[test]
fn spelling_out_the_effective_dispatch_is_not_a_change() {
    let broadcast_by_default = cluster_policy_with(&OpPolicyDefaults {
        dispatch: Some(Dispatch::Broadcast),
        ..OpPolicyDefaults::default()
    });
    let read = |body: &str| {
        ContractDescriptors::read(orders_pool(body), &package(), &broadcast_by_default).unwrap()
    };

    let outcome = check_breaking_changes(
        &read("message M {} service Orders { rpc Create(M) returns (M); }"),
        &read(
            "message M {} service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { dispatch: BROADCAST }; } }",
        ),
        &BTreeSet::new(),
    );

    assert_eq!(
        outcome,
        Ok(Compatible {
            removed_ops: Vec::new()
        })
    );
}

#[test]
fn removing_an_op_in_use_is_rpc_deleted() {
    let old = contract(
        "message M {} service Orders { rpc Create(M) returns (M); rpc Cancel(M) returns (M); }",
    );
    let new = contract("message M {} service Orders { rpc Cancel(M) returns (M); }");

    let breaking = check_breaking_changes(&old, &new, &BTreeSet::from([op(CREATE)])).unwrap_err();

    assert_eq!(
        breaking.as_slice(),
        [change(CREATE, BreakingChangeKind::RpcDeleted)].as_slice()
    );
}

#[test]
fn removing_an_op_not_in_use_is_allowed_and_recorded() {
    let old = contract(
        "message M {} service Orders { rpc Create(M) returns (M); rpc Cancel(M) returns (M); }",
    );
    let new = contract("message M {} service Orders { rpc Cancel(M) returns (M); }");

    let compatible = check_breaking_changes(
        &old,
        &new,
        &BTreeSet::from([op("acme.orders.v1.Orders/Cancel")]),
    )
    .unwrap();

    assert_eq!(compatible.removed_ops(), [op(CREATE)].as_slice());
}

#[test]
fn removing_a_service_removes_each_of_its_ops() {
    let old = contract(
        r"
message M {}
service Orders { rpc Create(M) returns (M); rpc Cancel(M) returns (M); }
service Audit { rpc Record(M) returns (M); }
",
    );
    let new = contract("message M {} service Audit { rpc Record(M) returns (M); }");

    assert_eq!(
        (
            removed_ops(&old, &new),
            check_breaking_changes(&old, &new, &BTreeSet::from([op(CREATE)]))
                .unwrap_err()
                .as_slice()
                .to_vec()
        ),
        (
            vec![op("acme.orders.v1.Orders/Cancel"), op(CREATE)],
            vec![change(CREATE, BreakingChangeKind::RpcDeleted)]
        )
    );
}

// Every non-breaking change is accepted.

#[test]
fn adding_messages_fields_enum_values_rpcs_and_services_is_allowed() {
    assert_eq!(
        changes(
            r"
enum State { STATE_UNSPECIFIED = 0; }
message Order { string id = 1; State state = 2; }
service Orders { rpc Create(Order) returns (Order); }
",
            r"
enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }
enum Priority { PRIORITY_UNSPECIFIED = 0; }
message Line { string sku = 1; }
message Order { string id = 1; State state = 2; repeated Line lines = 3; Priority priority = 4; }
service Orders { rpc Create(Order) returns (Order); rpc Cancel(Order) returns (Order); }
service Audit { rpc Record(Line) returns (Line); }
"
        ),
        Vec::new()
    );
}

#[test]
fn changing_any_option_other_than_dispatch_is_allowed() {
    assert_eq!(
        changes(
            r#"
message M { string id = 1; }
message Conflict {}
service Orders {
  option (ostrel.service_defaults) = { timeout: "30s" };
  rpc Create(M) returns (M);
}
"#,
            r#"
message M { string id = 1; }
message Conflict {}
service Orders {
  option (ostrel.service_defaults) = { timeout: "60s" authz: { serve: "true" } };
  rpc Create(M) returns (M) {
    option (ostrel.op) = {
      delivery: AT_LEAST_ONCE
      timeout: "10s"
      attempt_timeout: "5s"
      idempotency: { key_field: "id" window: "24h" scope: "tenant" }
      retry: { max_attempts: 3 retry_on: [NO_RESPONDERS, RESPONDER_LOST] }
      errors: ["Conflict"]
      authz: { call: "true" }
      expose: ["public"]
      max_request_bytes: 1024
    };
  }
}
"#
        ),
        Vec::new()
    );
}

#[test]
fn marking_elements_deprecated_is_allowed() {
    assert_eq!(
        changes(
            r"
enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }
message Order { string id = 1; State state = 2; }
service Orders { rpc Create(Order) returns (Order); rpc Cancel(Order) returns (Order); }
",
            r"
enum State { option deprecated = true; STATE_UNSPECIFIED = 0; STATE_OPEN = 1 [deprecated = true]; }
message Order { option deprecated = true; string id = 1 [deprecated = true]; State state = 2; }
service Orders {
  option deprecated = true;
  rpc Create(Order) returns (Order) { option deprecated = true; }
  rpc Cancel(Order) returns (Order);
}
"
        ),
        Vec::new()
    );
}

// Reachability.

#[test]
fn changes_to_unreachable_types_are_ignored() {
    assert_eq!(
        changes(
            r"
enum Unused { UNUSED_UNSPECIFIED = 0; UNUSED_X = 1; }
message Draft { string id = 1; }
message Order { string id = 1; }
service Orders { rpc Create(Order) returns (Order); }
",
            r"
enum Unused { UNUSED_UNSPECIFIED = 0; }
message Draft { int64 id = 1; }
message Order { string id = 1; }
service Orders { rpc Create(Order) returns (Order); }
"
        ),
        Vec::new()
    );
}

#[test]
fn deleting_unreachable_types_is_allowed() {
    assert_eq!(
        changes(
            "enum Unused { UNUSED_UNSPECIFIED = 0; } message Draft {} message Order {} service Orders { rpc Create(Order) returns (Order); }",
            "message Order {} service Orders { rpc Create(Order) returns (Order); }"
        ),
        Vec::new()
    );
}

#[test]
fn changes_to_declared_error_types_are_checked() {
    assert_eq!(
        changes(
            r#"
message M {}
message Conflict { string reason = 1; }
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { errors: ["Conflict"] }; } }
"#,
            r#"
message M {}
message Conflict { int32 reason = 1; }
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { errors: ["Conflict"] }; } }
"#
        ),
        vec![change(
            "acme.orders.v1.Conflict.reason",
            BreakingChangeKind::FieldTypeChanged {
                old: FieldType::Scalar(ScalarType::String),
                new: FieldType::Scalar(ScalarType::Int32),
            }
        )]
    );
}

#[test]
fn types_reachable_only_from_an_op_removed_without_use_are_not_checked() {
    assert_eq!(
        changes(
            r"
message M {}
message CancelRequest { string id = 1; }
service Orders { rpc Create(M) returns (M); rpc Cancel(CancelRequest) returns (M); }
",
            "message M {} service Orders { rpc Create(M) returns (M); }"
        ),
        Vec::new()
    );
}

#[test]
fn types_reachable_from_an_op_removed_in_use_are_checked() {
    let old = contract(
        r"
message M {}
message CancelRequest { string id = 1; }
service Orders { rpc Create(M) returns (M); rpc Cancel(CancelRequest) returns (M); }
",
    );
    let new = contract("message M {} service Orders { rpc Create(M) returns (M); }");
    let cancel = op("acme.orders.v1.Orders/Cancel");

    assert_eq!(
        check_breaking_changes(&old, &new, &BTreeSet::from([cancel]))
            .unwrap_err()
            .as_slice(),
        [
            change(
                "acme.orders.v1.Orders/Cancel",
                BreakingChangeKind::RpcDeleted
            ),
            change(
                "acme.orders.v1.CancelRequest",
                BreakingChangeKind::MessageDeleted
            ),
        ]
        .as_slice()
    );
}

#[test]
fn types_reachable_only_in_the_new_revision_are_not_checked() {
    assert_eq!(
        changes(
            r"
message Draft { string id = 1; }
message Order { string id = 1; }
service Orders { rpc Create(Order) returns (Order); }
",
            r"
message Draft { int64 id = 1; }
message Order { string id = 1; Draft draft = 2; }
service Orders { rpc Create(Order) returns (Order); }
"
        ),
        Vec::new()
    );
}

#[test]
fn a_package_missing_from_the_new_pool_removes_every_op() {
    let old = contract("message M {} service Orders { rpc Create(M) returns (M); }");
    let new = ContractDescriptors::read(
        pool_of(&[(
            "other/v1/other.proto",
            "syntax = \"proto3\";\npackage other.v1;\nmessage M {}\n",
        )]),
        &package(),
        &cluster_policy(),
    )
    .unwrap();

    assert_eq!(
        check_breaking_changes(&old, &new, &BTreeSet::new()),
        Ok(Compatible {
            removed_ops: vec![op(CREATE)]
        })
    );
}

// Reporting.

#[test]
fn every_breaking_change_is_reported_together_ops_then_messages_then_enums() {
    assert_eq!(
        changes(
            r"
enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }
message Line { string sku = 1; }
message Order { string id = 1; Line line = 2; State state = 3; }
service Orders { rpc Create(Order) returns (Order); rpc Cancel(Order) returns (Order); }
",
            r"
enum State { STATE_UNSPECIFIED = 0; }
message Line { bytes sku = 1; }
message Order { Line line = 2; State state = 3; }
service Orders { rpc Create(Order) returns (stream Order); rpc Cancel(stream Order) returns (Order); }
"
        ),
        vec![
            change(
                "acme.orders.v1.Orders/Cancel",
                BreakingChangeKind::ExchangePatternChanged {
                    old: ExchangePattern::RequestResponse,
                    new: ExchangePattern::StreamRequest,
                }
            ),
            change(
                CREATE,
                BreakingChangeKind::ExchangePatternChanged {
                    old: ExchangePattern::RequestResponse,
                    new: ExchangePattern::RequestStream,
                }
            ),
            change(
                "acme.orders.v1.Line.sku",
                BreakingChangeKind::FieldTypeChanged {
                    old: FieldType::Scalar(ScalarType::String),
                    new: FieldType::Scalar(ScalarType::Bytes),
                }
            ),
            change(
                "acme.orders.v1.Order.id",
                BreakingChangeKind::FieldDeleted { number: 1 }
            ),
            change(
                "acme.orders.v1.State.STATE_OPEN",
                BreakingChangeKind::EnumValueDeleted { number: 1 }
            ),
        ]
    );
}

#[test]
fn removed_ops_lists_the_ops_missing_from_the_new_revision_in_op_id_order() {
    let old = contract(
        "message M {} service Orders { rpc Create(M) returns (M); rpc Cancel(M) returns (M); rpc Get(M) returns (M); }",
    );
    let new = contract("message M {} service Orders { rpc Get(M) returns (M); }");

    assert_eq!(
        removed_ops(&old, &new),
        vec![op("acme.orders.v1.Orders/Cancel"), op(CREATE)]
    );
}

// Properties.

/// A generated contract: enums, messages whose fields refer to scalars, enums and messages in every
/// cardinality, and rpcs of every exchange pattern with options.
#[derive(Debug, Clone)]
struct Model {
    enums: Vec<u8>,
    messages: Vec<Vec<ModelField>>,
    rpcs: Vec<ModelRpc>,
    audit_service: bool,
    /// The enums and messages fields and rpcs refer to: those generated first, so that adding an enum or a
    /// message never changes what an existing field or rpc refers to.
    referable_enums: usize,
    referable_messages: usize,
}

#[derive(Debug, Clone)]
struct ModelField {
    type_choice: u8,
    label: u8,
    deprecated: bool,
}

#[derive(Debug, Clone)]
struct ModelRpc {
    request: u8,
    response: u8,
    client_streaming: bool,
    server_streaming: bool,
    broadcast: bool,
    timeout_secs: Option<u8>,
}

const SCALARS: [&str; 15] = [
    "double", "float", "int32", "int64", "uint32", "uint64", "sint32", "sint64", "fixed32",
    "fixed64", "sfixed32", "sfixed64", "bool", "string", "bytes",
];

impl Model {
    fn field_type(&self, choice: u8) -> String {
        let choice = usize::from(choice);
        let scalars = SCALARS.len();
        if choice < scalars {
            SCALARS[choice].to_owned()
        } else if self.referable_enums > 0 && choice < scalars + 5 {
            format!("E{}", (choice - scalars) % self.referable_enums)
        } else {
            format!("M{}", self.message_ref(choice))
        }
    }

    fn message_ref(&self, choice: usize) -> usize {
        choice % self.referable_messages
    }

    fn render(&self) -> String {
        let mut source = String::new();
        for (index, values) in self.enums.iter().enumerate() {
            write!(source, "enum E{index} {{ E{index}_UNSPECIFIED = 0;").unwrap();
            for value in 1..=*values {
                write!(source, " E{index}_V{value} = {value};").unwrap();
            }
            writeln!(
                source,
                " reserved 100 to 110; reserved \"E{index}_GONE\"; }}"
            )
            .unwrap();
        }
        for (index, fields) in self.messages.iter().enumerate() {
            write!(source, "message M{index} {{").unwrap();
            let mut oneof_members = String::new();
            for (position, field) in fields.iter().enumerate() {
                let number = position + 1;
                let field_type = self.field_type(field.type_choice);
                let options = if field.deprecated {
                    " [deprecated = true]"
                } else {
                    ""
                };
                let declaration =
                    |label: &str| format!(" {label}{field_type} f{number} = {number}{options};");
                match field.label % 5 {
                    0 => source.push_str(&declaration("")),
                    1 => source.push_str(&declaration("optional ")),
                    2 => source.push_str(&declaration("repeated ")),
                    3 => write!(
                        source,
                        " map<string, {field_type}> f{number} = {number}{options};"
                    )
                    .unwrap(),
                    _ => oneof_members.push_str(&declaration("")),
                }
            }
            if !oneof_members.is_empty() {
                write!(source, " oneof choice {{{oneof_members} }}").unwrap();
            }
            writeln!(source, " reserved 1000 to 1010; reserved \"gone\"; }}").unwrap();
        }
        source.push_str("service Orders {\n");
        for (index, rpc) in self.rpcs.iter().enumerate() {
            let request = self.message_ref(usize::from(rpc.request));
            let response = self.message_ref(usize::from(rpc.response));
            let client = if rpc.client_streaming { "stream " } else { "" };
            let server = if rpc.server_streaming { "stream " } else { "" };
            let mut options = String::new();
            if rpc.broadcast {
                options.push_str("dispatch: BROADCAST ");
            }
            if let Some(seconds) = rpc.timeout_secs {
                write!(options, "timeout: \"{seconds}s\"").unwrap();
            }
            writeln!(
                source,
                "  rpc R{index}({client}M{request}) returns ({server}M{response}) {{ option (ostrel.op) = {{ {options} }}; }}"
            )
            .unwrap();
        }
        source.push_str("}\n");
        if self.audit_service {
            source.push_str("service Audit { rpc Record(M0) returns (M0); }\n");
        }
        source
    }

    fn with(&self, addition: &Addition) -> Self {
        let mut model = self.clone();
        match addition {
            Addition::Field { message, field } => {
                let index = usize::from(*message) % model.messages.len();
                model.messages[index].push(field.clone());
            }
            Addition::EnumValue { enumeration } => {
                if !model.enums.is_empty() {
                    let index = usize::from(*enumeration) % model.enums.len();
                    model.enums[index] += 1;
                }
            }
            Addition::Enum => model.enums.push(1),
            Addition::Message => model.messages.push(Vec::new()),
            Addition::Rpc(rpc) => model.rpcs.push(rpc.clone()),
            Addition::Service => model.audit_service = true,
            Addition::Timeout { rpc, seconds } => {
                let index = usize::from(*rpc) % model.rpcs.len();
                model.rpcs[index].timeout_secs = Some(*seconds);
            }
            Addition::Deprecation { message } => {
                let index = usize::from(*message) % model.messages.len();
                for field in &mut model.messages[index] {
                    field.deprecated = true;
                }
            }
        }
        model
    }
}

/// A non-breaking change.
#[derive(Debug, Clone)]
enum Addition {
    Field { message: u8, field: ModelField },
    EnumValue { enumeration: u8 },
    Enum,
    Message,
    Rpc(ModelRpc),
    Service,
    Timeout { rpc: u8, seconds: u8 },
    Deprecation { message: u8 },
}

fn model_field() -> impl Strategy<Value = ModelField> {
    (0u8..30, 0u8..5, any::<bool>()).prop_map(|(type_choice, label, deprecated)| ModelField {
        type_choice,
        label,
        deprecated,
    })
}

fn model_rpc() -> impl Strategy<Value = ModelRpc> {
    (
        any::<u8>(),
        any::<u8>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        proptest::option::of(1u8..120),
    )
        .prop_map(
            |(request, response, client_streaming, server_streaming, broadcast, timeout_secs)| {
                ModelRpc {
                    request,
                    response,
                    client_streaming,
                    server_streaming,
                    broadcast,
                    timeout_secs,
                }
            },
        )
}

fn model() -> impl Strategy<Value = Model> {
    (
        proptest::collection::vec(0u8..4, 0..3),
        proptest::collection::vec(proptest::collection::vec(model_field(), 0..6), 1..5),
        proptest::collection::vec(model_rpc(), 1..4),
        any::<bool>(),
    )
        .prop_map(|(enums, messages, rpcs, audit_service)| Model {
            referable_enums: enums.len(),
            referable_messages: messages.len(),
            enums,
            messages,
            rpcs,
            audit_service,
        })
}

fn addition() -> impl Strategy<Value = Addition> {
    prop_oneof![
        (any::<u8>(), model_field())
            .prop_map(|(message, field)| Addition::Field { message, field }),
        any::<u8>().prop_map(|enumeration| Addition::EnumValue { enumeration }),
        Just(Addition::Enum),
        Just(Addition::Message),
        model_rpc().prop_map(Addition::Rpc),
        Just(Addition::Service),
        (any::<u8>(), 1u8..120).prop_map(|(rpc, seconds)| Addition::Timeout { rpc, seconds }),
        any::<u8>().prop_map(|message| Addition::Deprecation { message }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_revision_is_compatible_with_itself(model in model()) {
        let source = model.render();

        let outcome = check_breaking_changes(&contract(&source), &contract(&source), &BTreeSet::new());

        prop_assert_eq!(outcome, Ok(Compatible { removed_ops: Vec::new() }));
    }

    #[test]
    fn a_revision_is_compatible_with_itself_even_with_every_op_in_use(model in model()) {
        let source = model.render();
        let old = contract(&source);
        let in_use: BTreeSet<_> = old.ops().cloned().collect();

        let outcome = check_breaking_changes(&old, &contract(&source), &in_use);

        prop_assert_eq!(outcome, Ok(Compatible { removed_ops: Vec::new() }));
    }

    #[test]
    fn additive_changes_are_never_breaking(model in model(), addition in addition()) {
        let old = contract(&model.render());
        let new = contract(&model.with(&addition).render());
        let in_use: BTreeSet<_> = old.ops().cloned().collect();

        let outcome = check_breaking_changes(&old, &new, &in_use);

        prop_assert_eq!(outcome, Ok(Compatible { removed_ops: Vec::new() }));
    }

    #[test]
    fn a_responder_with_the_same_or_an_additive_revision_is_compatible(
        model in model(),
        addition in addition(),
    ) {
        let latest = contract(&model.render());
        let responder = contract(&model.with(&addition).render());
        let registered: Vec<_> = latest.ops().cloned().collect();

        prop_assert_eq!(check_responder_compatibility(&latest, &responder, &registered), Ok(()));
        prop_assert_eq!(check_responder_compatibility(&responder, &latest, &registered), Ok(()));
    }
}
