use std::collections::{BTreeMap, BTreeSet};

use prost::Message;
use prost_types::field_descriptor_proto::Label;
use prost_types::{DescriptorProto, EnumDescriptorProto, FileDescriptorProto, FileDescriptorSet};

use super::*;

const INTERNAL_PROTO_SOURCE: &str = include_str!("../../../proto/ostrel/internal/v1/records.proto");
const INTERNAL_FIELD_NUMBERS_LOCK: &str =
    include_str!("../../../proto/ostrel/internal/v1/field-numbers.lock");

fn descriptor_set() -> FileDescriptorSet {
    FileDescriptorSet::decode(FILE_DESCRIPTOR_SET).expect("the embedded descriptor set decodes")
}

fn file(name: &str) -> FileDescriptorProto {
    descriptor_set()
        .file
        .into_iter()
        .find(|file| file.name() == name)
        .unwrap_or_else(|| panic!("{name} is in the descriptor set"))
}

fn round_trip<M: Message + Default + PartialEq + std::fmt::Debug>(message: &M) {
    let decoded =
        M::decode(message.encode_to_vec().as_slice()).expect("an encoded message decodes");
    assert_eq!(&decoded, message);
}

#[test]
fn options_proto_compiles_into_package_ostrel() {
    let options = file("ostrel/options.proto");

    assert_eq!(options.package(), "ostrel");
    assert_eq!(options.syntax(), "proto3");
    assert_eq!(options.dependency, ["google/protobuf/descriptor.proto"]);
}

#[test]
fn options_proto_puts_the_java_classes_of_its_options_in_the_namespace_of_the_maven_group() {
    let options = file("ostrel/options.proto");

    assert_eq!(
        options
            .options
            .as_ref()
            .and_then(|file_options| file_options.java_package.as_deref()),
        Some("io.github.naharoo.ostrel.options")
    );
}

#[test]
fn gateway_proto_compiles_with_the_gateway_service_and_its_streaming_kinds() {
    let gateway = file("ostrel/gateway/v1/gateway.proto");
    let service = gateway
        .service
        .iter()
        .find(|service| service.name() == "Gateway")
        .expect("Gateway service");

    let methods: Vec<_> = service
        .method
        .iter()
        .map(|method| {
            (
                method.name(),
                method.client_streaming(),
                method.server_streaming(),
            )
        })
        .collect();
    assert_eq!(gateway.package(), "ostrel.gateway.v1");
    assert_eq!(
        methods,
        [
            ("Invoke", true, true),
            ("Attach", true, true),
            ("Cancel", false, false),
            ("GetCall", false, false),
            ("Session", true, true),
        ]
    );
}

#[test]
fn gateway_service_stubs_are_generated_for_the_gateway_service() {
    assert_eq!(
        gateway::v1::gateway_server::SERVICE_NAME,
        "ostrel.gateway.v1.Gateway"
    );
    assert!(
        std::any::type_name::<gateway::v1::gateway_client::GatewayClient<()>>()
            .ends_with("GatewayClient<()>")
    );
}

#[test]
fn op_extension_extends_method_options_with_number_50100() {
    let options = file("ostrel/options.proto");
    let op = options
        .extension
        .iter()
        .find(|extension| extension.name() == "op")
        .expect("op extension");

    assert_eq!(op.extendee(), ".google.protobuf.MethodOptions");
    assert_eq!(op.number(), 50100);
    assert_eq!(op.type_name(), ".ostrel.OpOptions");
}

#[test]
fn service_defaults_extension_extends_service_options_with_number_50101() {
    let options = file("ostrel/options.proto");
    let service_defaults = options
        .extension
        .iter()
        .find(|extension| extension.name() == "service_defaults")
        .expect("extension");

    assert_eq!(
        service_defaults.extendee(),
        ".google.protobuf.ServiceOptions"
    );
    assert_eq!(service_defaults.number(), 50101);
    assert_eq!(service_defaults.type_name(), ".ostrel.OpOptions");
}

#[test]
fn options_proto_declares_exactly_the_two_ostrel_extensions() {
    let options = file("ostrel/options.proto");

    let names: Vec<_> = options
        .extension
        .iter()
        .map(prost_types::FieldDescriptorProto::name)
        .collect();
    assert_eq!(names, ["op", "service_defaults"]);
}

fn enum_value_names_by_scope(set: &FileDescriptorSet) -> BTreeMap<String, Vec<String>> {
    fn collect_message(
        scope: &str,
        message: &DescriptorProto,
        values: &mut BTreeMap<String, Vec<String>>,
    ) {
        let message_scope = format!("{scope}.{}", message.name());
        for enumeration in &message.enum_type {
            collect_enum(&message_scope, enumeration, values);
        }
        for nested in &message.nested_type {
            collect_message(&message_scope, nested, values);
        }
    }
    fn collect_enum(
        scope: &str,
        enumeration: &EnumDescriptorProto,
        values: &mut BTreeMap<String, Vec<String>>,
    ) {
        values.entry(scope.to_owned()).or_default().extend(
            enumeration
                .value
                .iter()
                .map(|value| value.name().to_owned()),
        );
    }

    let mut values = BTreeMap::new();
    for file in set
        .file
        .iter()
        .filter(|file| file.package().starts_with("ostrel"))
    {
        for enumeration in &file.enum_type {
            collect_enum(file.package(), enumeration, &mut values);
        }
        for message in &file.message_type {
            collect_message(file.package(), message, &mut values);
        }
    }
    values
}

#[test]
fn enum_value_names_are_unique_within_each_ostrel_scope() {
    let values = enum_value_names_by_scope(&descriptor_set());

    let duplicates: Vec<_> = values
        .iter()
        .flat_map(|(scope, names)| {
            let mut seen = BTreeSet::new();
            names
                .iter()
                .filter(move |name| !seen.insert(*name))
                .map(move |name| format!("{scope}.{name}"))
        })
        .collect();
    assert!(
        values.contains_key("ostrel"),
        "the ostrel package scope is checked"
    );
    assert_eq!(duplicates, Vec::<String>::new());
}

#[test]
fn op_options_round_trip_with_every_field_set() {
    let options = OpOptions {
        dispatch: Dispatch::Broadcast.into(),
        delivery: Delivery::AtLeastOnce.into(),
        timeout: Some("30s".to_owned()),
        attempt_timeout: Some("5s".to_owned()),
        wait_for_responder: Some("2s".to_owned()),
        idempotency: Some(Idempotency {
            source: Some(idempotency::Source::KeyField("order_id".to_owned())),
            window: Some("24h".to_owned()),
            scope: Some("tenant".to_owned()),
            max_cached_result_bytes: Some(262_144),
        }),
        retry: Some(Retry {
            max_attempts: Some(3),
            backoff: Some(Backoff {
                initial: Some("200ms".to_owned()),
                multiplier: Some(2.0),
                max: Some("10s".to_owned()),
                jitter: Jitter::Full.into(),
            }),
            retry_on: vec![RetryOn::NoResponders.into(), RetryOn::ResponderLost.into()],
            prefer_different_responder: Some(true),
        }),
        max_redeliveries: Some(3),
        errors: vec!["OrderAlreadyExists".to_owned()],
        authz: Some(Authz {
            call: Some("'orders.write' in user.scopes".to_owned()),
            serve: Some("client.labels.team == 'orders'".to_owned()),
            cancel: Some("true".to_owned()),
        }),
        expose: vec!["internal".to_owned(), "public".to_owned()],
        group_selection: Some(GroupSelection {
            prefer_instance_labels: std::collections::HashMap::new(),
            prefer_instance_wait: None,
            mode: group_selection::Mode::Preferred.into(),
            preferred: vec!["eu".to_owned()],
            target: None,
        }),
        collect: Some(Collect {
            policy: collect::Policy::Quorum.into(),
            quorum: Some(2),
        }),
        stream: Some(StreamOptions {
            window_items: Some(128),
            window_bytes: Some(1_048_576),
            max_item_bytes: Some(65_536),
            max_items: Some(10_000),
            idle_timeout: Some("10m".to_owned()),
            validate_items: Some(false),
        }),
        progress_interval: Some("60s".to_owned()),
        quotas: vec![Quota {
            name: "per-tenant".to_owned(),
            kind: quota::Kind::Rate.into(),
            key: "tenant".to_owned(),
            rate_per_second: Some(50.0),
            burst: Some(100),
            max_in_flight: None,
            mode: quota::Mode::Local.into(),
        }],
        max_request_bytes: Some(1_048_576),
        max_response_bytes: Some(2_097_152),
        group_max_in_flight: Some(16),
        result_retention: Some("15m".to_owned()),
        encrypt_payloads: Some(true),
        inspectable: Some(false),
        log_payloads: Some(false),
        json_unknown_fields: JsonUnknownFields::Ignore.into(),
        forward_token: Some(true),
    };

    round_trip(&options);
}

#[test]
fn op_options_keep_a_zero_value_distinct_from_an_absent_one() {
    let explicit_zero = OpOptions {
        max_redeliveries: Some(0),
        inspectable: Some(false),
        ..OpOptions::default()
    };

    let decoded = OpOptions::decode(explicit_zero.encode_to_vec().as_slice()).expect("decodes");
    let absent =
        OpOptions::decode(OpOptions::default().encode_to_vec().as_slice()).expect("decodes");

    assert_eq!(
        (decoded.max_redeliveries, decoded.inspectable),
        (Some(0), Some(false))
    );
    assert_eq!((absent.max_redeliveries, absent.inspectable), (None, None));
}

#[test]
fn idempotency_key_header_source_round_trips() {
    round_trip(&Idempotency {
        source: Some(idempotency::Source::KeyHeader(true)),
        ..Idempotency::default()
    });
}

#[test]
fn invoke_client_header_frame_round_trips() {
    use gateway::v1::{CallHeader, InvokeClientFrame, TraceContext, invoke_client_frame::Frame};

    let frame = InvokeClientFrame {
        frame: Some(Frame::Header(CallHeader {
            op: "acme.orders.v1.Orders/Create".to_owned(),
            payload: Some(vec![0x0a, 0x02, 0x6f, 0x31]),
            idempotency_key: "k-1".to_owned(),
            timeout: Some(prost_types::Duration {
                seconds: 5,
                nanos: 0,
            }),
            max_attempts: 2,
            metadata: [("x-team".to_owned(), "orders".to_owned())].into(),
            trace: Some(TraceContext {
                traceparent: "00-abc-def-01".to_owned(),
                ..TraceContext::default()
            }),
            initial_credits: 64,
            type_name: "acme.orders.v1.CreateOrderRequest".to_owned(),
            ..CallHeader::default()
        })),
    };

    round_trip(&frame);
}

#[test]
fn invoke_server_final_frame_round_trips_with_its_outcome() {
    use gateway::v1::{
        AppError, Executed, Final, InvokeServerFrame, Outcome, OutcomeCode,
        invoke_server_frame::Frame,
    };

    let frame = InvokeServerFrame {
        frame: Some(Frame::Final(Final {
            outcome: Some(Outcome {
                code: OutcomeCode::AppError.into(),
                executed: Executed::Yes.into(),
                app_error: Some(AppError {
                    r#type: "acme.orders.v1.OrderAlreadyExists".to_owned(),
                    payload: vec![1, 2, 3],
                    retryable: false,
                    message: "exists".to_owned(),
                }),
                attempts: 1,
                call_id: "c_0190f3c4-1b2c-7d3e-8f40-123456789abc".to_owned(),
                ..Outcome::default()
            }),
            ..Final::default()
        })),
    };

    round_trip(&frame);
}

#[test]
fn session_invocation_frame_round_trips() {
    use gateway::v1::{
        AttemptRef, AttributeValue, ExchangePattern, Identity, Invocation, SessionServerFrame,
        attribute_value, session_server_frame::Frame,
    };

    let frame = SessionServerFrame {
        frame: Some(Frame::Invocation(Invocation {
            r#ref: Some(AttemptRef {
                call_id: "c_1".to_owned(),
                branch: String::new(),
                attempt: 2,
            }),
            op: "acme.orders.v1.Orders/Watch".to_owned(),
            revision: 7,
            exchange_pattern: ExchangePattern::RequestStream.into(),
            deadline: Some(prost_types::Timestamp {
                seconds: 1_800_000_000,
                nanos: 0,
            }),
            client: Some(Identity {
                id: "orders-api".to_owned(),
                attributes: [("team".to_owned(), "orders".to_owned())]
                    .into_iter()
                    .map(|(name, text)| {
                        (
                            name,
                            AttributeValue {
                                kind: Some(attribute_value::Kind::StringValue(text)),
                            },
                        )
                    })
                    .collect(),
                labels: [("team".to_owned(), "orders".to_owned())].into(),
            }),
            ..Invocation::default()
        })),
    };

    round_trip(&frame);
}

#[test]
fn session_result_frame_round_trips_each_result_kind() {
    use gateway::v1::{
        CancelAck, Failure, Result as AttemptResult, SessionClientFrame, result,
        session_client_frame,
    };

    for kind in [
        result::Result::Payload(vec![9, 9]),
        result::Result::Failure(Failure {
            detail: "boom".to_owned(),
            detail_code: "HANDLER_PANIC".to_owned(),
        }),
        result::Result::Cancelled(CancelAck {}),
    ] {
        round_trip(&SessionClientFrame {
            frame: Some(session_client_frame::Frame::Result(AttemptResult {
                r#ref: None,
                result: Some(kind),
            })),
        });
    }
}

const INTERNAL_RECORDS: [&str; 6] = [
    "CallRecordInit",
    "PolicySnapshot",
    "ForwardBlob",
    "StoredResult",
    "WrappedDek",
    "AuditEvent",
];

#[test]
fn internal_records_exist_in_package_ostrel_internal_v1() {
    let records = file("ostrel/internal/v1/records.proto");

    let names: BTreeSet<_> = records
        .message_type
        .iter()
        .map(DescriptorProto::name)
        .collect();
    assert_eq!(records.package(), "ostrel.internal.v1");
    for record in INTERNAL_RECORDS {
        assert!(names.contains(record), "{record} is declared");
    }
}

#[test]
fn internal_records_document_their_field_number_discipline() {
    assert!(INTERNAL_PROTO_SOURCE.contains("Field-number discipline"));
    assert!(INTERNAL_PROTO_SOURCE.contains("field-numbers.lock"));
}

#[test]
fn call_record_init_round_trips_with_its_policy_snapshot() {
    use internal::v1::{CallRecordInit, PolicySnapshot, policy_snapshot};

    let record = CallRecordInit {
        call_id: "c_1".to_owned(),
        op_id: "acme.orders.v1.Orders/Create".to_owned(),
        contract: "acme.orders.v1".to_owned(),
        revision: 3,
        content_hash: "sha256:00".to_owned(),
        exchange_pattern: gateway::v1::ExchangePattern::RequestResponse.into(),
        policy: Some(PolicySnapshot {
            delivery: Delivery::AtLeastOnce.into(),
            timeout_ms: 30_000,
            attempt_timeout_ms: Some(5_000),
            idempotency: Some(policy_snapshot::Idempotency {
                source: Some(policy_snapshot::idempotency::Source::KeyField(
                    "order_id".to_owned(),
                )),
                window_ms: 86_400_000,
                scope: "tenant".to_owned(),
                max_cached_result_bytes: 262_144,
            }),
            stream: Some(policy_snapshot::Stream {
                max_items: None,
                ..policy_snapshot::Stream::default()
            }),
            group_max_in_flight: Some(policy_snapshot::GroupLimits {
                default_limit: Some(8),
                per_group: [("eu".to_owned(), 2)].into(),
            }),
            ..PolicySnapshot::default()
        }),
        tenant: "acme".to_owned(),
        request: vec![1, 2, 3],
        stop_grace_ms: 10_000,
        pinned_group: "tenant-acme".to_owned(),
        ..CallRecordInit::default()
    };

    round_trip(&record);
}

#[test]
fn policy_snapshot_keeps_unlimited_distinct_from_zero() {
    use internal::v1::{PolicySnapshot, policy_snapshot::GroupLimits};

    let zero = PolicySnapshot {
        group_max_in_flight: Some(GroupLimits {
            default_limit: Some(0),
            ..GroupLimits::default()
        }),
        ..PolicySnapshot::default()
    };

    let decoded = PolicySnapshot::decode(zero.encode_to_vec().as_slice()).expect("decodes");
    let unlimited = PolicySnapshot::decode(PolicySnapshot::default().encode_to_vec().as_slice())
        .expect("decodes");

    assert_eq!(
        decoded
            .group_max_in_flight
            .and_then(|limits| limits.default_limit),
        Some(0)
    );
    assert_eq!(unlimited.attempt_timeout_ms, None);
}

#[test]
fn forward_blob_stored_result_wrapped_dek_and_audit_event_round_trip() {
    use internal::v1::{
        AuditEvent, ForwardBlob, KeyProviderKind, StoredResult, WrappedDek, audit_event::Actor,
    };

    round_trip(&ForwardBlob {
        client: Some(gateway::v1::Identity {
            id: "orders-api".to_owned(),
            ..gateway::v1::Identity::default()
        }),
        user: None,
    });
    round_trip(&StoredResult {
        outcome: Some(gateway::v1::Outcome {
            code: gateway::v1::OutcomeCode::Ok.into(),
            ..Default::default()
        }),
        payload: vec![7],
        branches: vec![],
    });
    round_trip(&WrappedDek {
        dek_id: "d_1".to_owned(),
        provider: KeyProviderKind::AwsKms.into(),
        master_key_id: "alias/ostrel".to_owned(),
        wrapped_key: vec![0xAB; 32],
        encryption_context: [("ostrel:tenant".to_owned(), "acme".to_owned())].into(),
        tenant: "acme".to_owned(),
        op: "*".to_owned(),
        created_at_unix_us: 1_700_000_000_000_000,
        expires_at_unix_us: 1_700_003_600_000_000,
    });
    round_trip(&AuditEvent {
        id: "a_1".to_owned(),
        at_unix_us: 1_700_000_000_000_000,
        actor: Some(Actor {
            surface: "admin_api".to_owned(),
            subject: "alice".to_owned(),
            ..Actor::default()
        }),
        action: "payload.viewed".to_owned(),
        target: "c_1".to_owned(),
        details: Some(prost_types::Struct::default()),
        outcome: "allowed".to_owned(),
        trace_id: String::new(),
    });
}

/// One `field` or `value` entry of the field-number lock: `<kind> <path> = <number> <shape>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct LockEntry {
    path: String,
    number: i32,
    shape: String,
}

impl LockEntry {
    fn line(&self) -> String {
        format!("{} = {} {}", self.path, self.number, self.shape)
    }
}

fn parse_lock(lock: &str) -> BTreeSet<LockEntry> {
    lock.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (path, rest) = line
                .split_once(" = ")
                .unwrap_or_else(|| panic!("malformed lock line: {line}"));
            let (number, shape) = rest.split_once(' ').unwrap_or((rest, ""));
            LockEntry {
                path: path.to_owned(),
                number: number
                    .parse()
                    .unwrap_or_else(|_| panic!("malformed number in lock line: {line}")),
                shape: shape.to_owned(),
            }
        })
        .collect()
}

#[derive(Default)]
struct Reservations {
    names: BTreeSet<String>,
    numbers: Vec<(i32, i32)>,
}

impl Reservations {
    fn covers(&self, name: &str, number: i32) -> bool {
        self.names.contains(name)
            && self
                .numbers
                .iter()
                .any(|(start, end)| (*start..=*end).contains(&number))
    }
}

fn field_shape(field: &prost_types::FieldDescriptorProto) -> String {
    let cardinality = match (field.label(), field.proto3_optional()) {
        (Label::Repeated, _) => "repeated",
        (_, true) => "optional",
        (Label::Optional | Label::Required, false) => "singular",
    };
    let field_type = field
        .type_name
        .clone()
        .unwrap_or_else(|| field.r#type().as_str_name().to_owned());
    format!("{cardinality} {field_type}")
}

fn collect_message_entries(
    scope: &str,
    message: &DescriptorProto,
    entries: &mut BTreeSet<LockEntry>,
    reservations: &mut BTreeMap<String, Reservations>,
) {
    let path = format!("{scope}.{}", message.name());
    let reserved = reservations.entry(path.clone()).or_default();
    reserved.names.extend(message.reserved_name.iter().cloned());
    reserved.numbers.extend(
        message
            .reserved_range
            .iter()
            .map(|range| (range.start(), range.end() - 1)),
    );
    for field in &message.field {
        entries.insert(LockEntry {
            path: format!("{path}.{}", field.name()),
            number: field.number(),
            shape: field_shape(field),
        });
    }
    for enumeration in &message.enum_type {
        collect_enum_entries(&path, enumeration, entries, reservations);
    }
    for nested in &message.nested_type {
        collect_message_entries(&path, nested, entries, reservations);
    }
}

fn collect_enum_entries(
    scope: &str,
    enumeration: &EnumDescriptorProto,
    entries: &mut BTreeSet<LockEntry>,
    reservations: &mut BTreeMap<String, Reservations>,
) {
    let path = format!("{scope}.{}", enumeration.name());
    let reserved = reservations.entry(path.clone()).or_default();
    reserved
        .names
        .extend(enumeration.reserved_name.iter().cloned());
    reserved.numbers.extend(
        enumeration
            .reserved_range
            .iter()
            .map(|range| (range.start(), range.end())),
    );
    for value in &enumeration.value {
        entries.insert(LockEntry {
            path: format!("{path}.{}", value.name()),
            number: value.number(),
            shape: "enum_value".to_owned(),
        });
    }
}

fn internal_entries() -> (BTreeSet<LockEntry>, BTreeMap<String, Reservations>) {
    let mut entries = BTreeSet::new();
    let mut reservations = BTreeMap::new();
    for file in descriptor_set()
        .file
        .iter()
        .filter(|file| file.package() == "ostrel.internal.v1")
    {
        let scope = file.package();
        for message in &file.message_type {
            collect_message_entries(scope, message, &mut entries, &mut reservations);
        }
        for enumeration in &file.enum_type {
            collect_enum_entries(scope, enumeration, &mut entries, &mut reservations);
        }
    }
    (entries, reservations)
}

fn lock_violations(
    locked: &BTreeSet<LockEntry>,
    current: &BTreeSet<LockEntry>,
    reservations: &BTreeMap<String, Reservations>,
) -> Vec<String> {
    let current_by_path: BTreeMap<_, _> = current
        .iter()
        .map(|entry| (entry.path.as_str(), entry))
        .collect();
    locked
        .iter()
        .filter_map(|locked| match current_by_path.get(locked.path.as_str()) {
            Some(entry) if *entry == locked => None,
            Some(entry) => Some(format!(
                "changed: locked `{}`, now `{}`",
                locked.line(),
                entry.line()
            )),
            None => {
                let (owner, name) = locked
                    .path
                    .rsplit_once('.')
                    .expect("a lock path has an owner");
                let reserved = reservations
                    .get(owner)
                    .is_some_and(|owner| owner.covers(name, locked.number));
                (!reserved).then(|| {
                    format!(
                        "removed without reserving its number and name: `{}`",
                        locked.line()
                    )
                })
            }
        })
        .collect()
}

#[test]
fn internal_field_numbers_never_change_or_disappear_without_being_reserved() {
    let (current, reservations) = internal_entries();

    let violations = lock_violations(
        &parse_lock(INTERNAL_FIELD_NUMBERS_LOCK),
        &current,
        &reservations,
    );

    assert_eq!(violations, Vec::<String>::new());
}

fn entry(path: &str, number: i32, shape: &str) -> LockEntry {
    LockEntry {
        path: path.to_owned(),
        number,
        shape: shape.to_owned(),
    }
}

#[test]
fn lock_violations_report_a_renumbered_field() {
    let locked = BTreeSet::from([entry("p.M.a", 1, "singular TYPE_STRING")]);
    let current = BTreeSet::from([entry("p.M.a", 2, "singular TYPE_STRING")]);

    let violations = lock_violations(&locked, &current, &BTreeMap::new());

    assert_eq!(
        violations,
        ["changed: locked `p.M.a = 1 singular TYPE_STRING`, now `p.M.a = 2 singular TYPE_STRING`"]
    );
}

#[test]
fn lock_violations_report_a_field_whose_type_or_cardinality_changed() {
    let locked = BTreeSet::from([
        entry("p.M.a", 1, "singular TYPE_STRING"),
        entry("p.M.b", 2, "singular TYPE_UINT64"),
    ]);
    let current = BTreeSet::from([
        entry("p.M.a", 1, "singular TYPE_BYTES"),
        entry("p.M.b", 2, "optional TYPE_UINT64"),
    ]);

    let violations = lock_violations(&locked, &current, &BTreeMap::new());

    assert_eq!(violations.len(), 2);
}

#[test]
fn lock_violations_report_a_removed_field_that_is_not_reserved() {
    let locked = BTreeSet::from([entry("p.M.a", 1, "singular TYPE_STRING")]);
    let number_only = Reservations {
        names: BTreeSet::new(),
        numbers: vec![(1, 1)],
    };

    let violations = lock_violations(
        &locked,
        &BTreeSet::new(),
        &BTreeMap::from([("p.M".to_owned(), number_only)]),
    );

    assert_eq!(
        violations,
        ["removed without reserving its number and name: `p.M.a = 1 singular TYPE_STRING`"]
    );
}

#[test]
fn lock_violations_accept_a_removed_field_whose_number_and_name_are_reserved() {
    let locked = BTreeSet::from([entry("p.M.a", 1, "singular TYPE_STRING")]);
    let reserved = Reservations {
        names: BTreeSet::from(["a".to_owned()]),
        numbers: vec![(1, 1)],
    };

    let violations = lock_violations(
        &locked,
        &BTreeSet::new(),
        &BTreeMap::from([("p.M".to_owned(), reserved)]),
    );

    assert_eq!(violations, Vec::<String>::new());
}

#[test]
fn every_internal_field_number_is_locked() {
    let locked = parse_lock(INTERNAL_FIELD_NUMBERS_LOCK);

    let unlocked: Vec<String> = internal_entries()
        .0
        .into_iter()
        .filter(|entry| !locked.contains(entry))
        .map(|entry| entry.line())
        .collect();

    assert_eq!(
        unlocked,
        Vec::<String>::new(),
        "append these lines to field-numbers.lock"
    );
}

#[test]
fn lock_parser_reads_back_a_formatted_entry_and_skips_comments_and_blank_lines() {
    let entry = LockEntry {
        path: "a.B.c".to_owned(),
        number: 3,
        shape: "optional TYPE_UINT64".to_owned(),
    };

    assert_eq!(
        parse_lock(&format!("# comment\n\n{}\n", entry.line())),
        BTreeSet::from([entry])
    );
}

#[test]
fn reservations_cover_a_removed_entry_only_when_both_its_number_and_name_are_reserved() {
    let reserved = Reservations {
        names: BTreeSet::from(["old".to_owned()]),
        numbers: vec![(4, 6)],
    };

    assert!(reserved.covers("old", 5));
    assert!(!reserved.covers("old", 7));
    assert!(!reserved.covers("other", 5));
}

fn gateway_message(name: &str) -> Option<DescriptorProto> {
    file("ostrel/gateway/v1/gateway.proto")
        .message_type
        .into_iter()
        .find(|message| message.name() == name)
}

fn gateway_field(message: &str, field: &str) -> (i32, String) {
    let message = gateway_message(message).unwrap_or_else(|| panic!("{message} is declared"));
    let field = message
        .field
        .iter()
        .find(|candidate| candidate.name() == field)
        .unwrap_or_else(|| panic!("{} has a field {field}", message.name()));
    (field.number(), field_shape(field))
}

#[test]
fn an_invocation_names_its_registration_in_field_23() {
    assert_eq!(
        gateway_field("Invocation", "reg_id"),
        (23, "singular TYPE_STRING".to_owned())
    );
}

#[test]
fn accepted_carries_the_keepalive_interval_in_field_9() {
    assert_eq!(
        gateway_field("Accepted", "keepalive_interval"),
        (9, "singular .google.protobuf.Duration".to_owned())
    );
}

#[test]
fn accepted_carries_the_initial_grant_of_up_in_fields_10_and_11() {
    let fields: Vec<_> = gateway_field_names("Accepted")
        .into_iter()
        .filter(|(number, _name)| *number >= 10)
        .collect();
    assert_eq!(
        fields,
        [
            (10, "up_credits".to_owned()),
            (11, "up_credit_bytes".to_owned())
        ]
    );
}

#[test]
fn a_heartbeat_carries_only_its_in_flight_attempts() {
    let heartbeat = gateway_message("Heartbeat").expect("Heartbeat is declared");

    let fields: Vec<_> = heartbeat
        .field
        .iter()
        .map(|field| (field.name(), field.number()))
        .collect();
    assert_eq!(fields, [("in_flight", 1)]);
}

#[test]
fn a_heartbeat_reserves_the_number_and_the_name_of_the_removed_regs() {
    let heartbeat = gateway_message("Heartbeat").expect("Heartbeat is declared");

    let numbers: Vec<_> = heartbeat
        .reserved_range
        .iter()
        .map(|range| (range.start(), range.end()))
        .collect();
    assert_eq!(numbers, [(2, 3)]);
    assert_eq!(heartbeat.reserved_name, ["regs"]);
}

#[test]
fn the_per_registration_credit_report_is_gone_from_the_wire() {
    assert!(gateway_message("RegCredits").is_none());
}

#[test]
fn the_node_answers_a_drain_with_a_drained_frame_in_field_14_of_the_session_server_frame() {
    assert_eq!(
        gateway_field("SessionServerFrame", "drained"),
        (14, "singular .ostrel.gateway.v1.Drained".to_owned())
    );
    let drained = gateway_message("Drained").expect("Drained is declared");
    assert_eq!(
        drained.field,
        Vec::<prost_types::FieldDescriptorProto>::new()
    );
}

#[test]
fn the_drain_frame_a_responder_sends_keeps_field_11() {
    assert_eq!(
        gateway_field("SessionClientFrame", "drain"),
        (11, "singular .ostrel.gateway.v1.Drain".to_owned())
    );
}

#[test]
fn the_frames_a_caller_is_sent_as_a_call_proceeds_keep_their_fields() {
    for (field, expected) in [
        ("accepted", (1, "singular .ostrel.gateway.v1.Accepted")),
        ("progress", (4, "singular .ostrel.gateway.v1.Progress")),
        ("branch", (5, "singular .ostrel.gateway.v1.BranchResult")),
        ("final", (6, "singular .ostrel.gateway.v1.Final")),
        ("moved", (7, "singular .ostrel.gateway.v1.Moved")),
    ] {
        assert_eq!(
            gateway_field("InvokeServerFrame", field),
            (expected.0, expected.1.to_owned()),
            "{field}"
        );
    }
}

#[test]
fn accepted_says_whether_the_call_was_attached_to_an_existing_one() {
    assert_eq!(
        gateway_field("Accepted", "attached"),
        (2, "singular TYPE_BOOL".to_owned())
    );
}

#[test]
fn a_declared_error_carries_a_retryable_flag_and_a_message() {
    assert_eq!(
        gateway_field("AppError", "retryable"),
        (3, "singular TYPE_BOOL".to_owned())
    );
    assert_eq!(
        gateway_field("AppError", "message"),
        (4, "singular TYPE_STRING".to_owned())
    );
}

#[test]
fn an_invocation_carries_the_contracts_own_request_and_response_types() {
    assert_eq!(
        gateway_field("Invocation", "request_type"),
        (20, "singular TYPE_STRING".to_owned())
    );
    assert_eq!(
        gateway_field("Invocation", "response_type"),
        (21, "singular TYPE_STRING".to_owned())
    );
}

#[test]
fn a_cancel_request_selects_a_call_by_id_or_by_idempotency_key() {
    let request = gateway_message("CancelRequest").expect("CancelRequest is declared");

    let selector: Vec<_> = request
        .field
        .iter()
        .filter(|field| field.oneof_index.is_some())
        .map(|field| (field.name(), field.number(), field_shape(field)))
        .collect();
    assert_eq!(
        selector,
        [
            ("call_id", 1, "singular TYPE_STRING".to_owned()),
            (
                "key",
                2,
                "singular .ostrel.gateway.v1.KeySelector".to_owned()
            ),
        ]
    );
    assert_eq!(
        gateway_field("KeySelector", "idempotency_key"),
        (2, "singular TYPE_STRING".to_owned())
    );
}

#[test]
fn a_cancel_response_carries_the_status_that_names_the_call() {
    assert_eq!(
        gateway_field("CancelResponse", "status"),
        (1, "singular .ostrel.gateway.v1.CallStatus".to_owned())
    );
    assert_eq!(
        gateway_field("CallStatus", "call_id"),
        (1, "singular TYPE_STRING".to_owned())
    );
}

#[test]
fn the_node_sends_a_responder_a_cancel_invocation_in_field_7() {
    assert_eq!(
        gateway_field("SessionServerFrame", "cancel"),
        (7, "singular .ostrel.gateway.v1.CancelInvocation".to_owned())
    );
}

fn gateway_oneof(message: &str, field: &str) -> Option<String> {
    let message = gateway_message(message).unwrap_or_else(|| panic!("{message} is declared"));
    let field = message
        .field
        .iter()
        .find(|candidate| candidate.name() == field)
        .unwrap_or_else(|| panic!("{} has a field {field}", message.name()));
    field.oneof_index.map(|index| {
        let index = usize::try_from(index).expect("a oneof index is not negative");
        message.oneof_decl[index].name().to_owned()
    })
}

#[test]
fn a_key_selector_names_the_op_in_field_1() {
    assert_eq!(
        gateway_field("KeySelector", "op"),
        (1, "singular TYPE_STRING".to_owned())
    );
}

#[test]
fn a_cancel_invocation_names_its_attempt_and_its_reason() {
    assert_eq!(
        gateway_field("CancelInvocation", "ref"),
        (1, "singular .ostrel.gateway.v1.AttemptRef".to_owned())
    );
    assert_eq!(
        gateway_field("CancelInvocation", "reason"),
        (2, "singular TYPE_STRING".to_owned())
    );
}

#[test]
fn the_frames_added_to_the_streams_are_members_of_the_oneof_of_their_message() {
    for (message, field) in [
        ("SessionServerFrame", "drained"),
        ("SessionServerFrame", "cancel"),
        ("InvokeServerFrame", "progress"),
        ("InvokeServerFrame", "branch"),
        ("InvokeServerFrame", "moved"),
    ] {
        assert_eq!(
            gateway_oneof(message, field),
            Some("frame".to_owned()),
            "{message}.{field}"
        );
    }
}

const REMOVED_REGS_FIELD: [u8; 9] = [0x12, 0x07, 0x0a, 0x03, b'a', b'b', b'c', 0x10, 0x02];

#[test]
fn a_heartbeat_that_still_carries_the_removed_regs_is_read_as_one_without_them() {
    let without = gateway::v1::Heartbeat {
        in_flight: vec![gateway::v1::AttemptHeartbeat {
            r#ref: Some(gateway::v1::AttemptRef {
                call_id: "the-call".to_owned(),
                branch: String::new(),
                attempt: 1,
            }),
            progress: None,
        }],
    };
    let mut bytes = without.encode_to_vec();
    bytes.extend_from_slice(&REMOVED_REGS_FIELD);

    let decoded = gateway::v1::Heartbeat::decode(bytes.as_slice()).expect("regs is skipped");

    assert_eq!(decoded, without);
}

fn gateway_field_names(message: &str) -> Vec<(i32, String)> {
    let message = gateway_message(message).unwrap_or_else(|| panic!("{message} is declared"));
    message
        .field
        .iter()
        .map(|field| (field.number(), field.name().to_owned()))
        .collect()
}

#[test]
fn a_call_header_grants_the_bytes_of_its_initial_credits_in_field_15() {
    assert_eq!(
        gateway_field("CallHeader", "initial_credit_bytes"),
        (15, "singular TYPE_UINT64".to_owned())
    );
    assert_eq!(
        gateway_field("CallHeader", "initial_credits"),
        (11, "singular TYPE_UINT32".to_owned())
    );
}

#[test]
fn an_invocation_carries_the_bytes_of_its_initial_credits_in_field_25() {
    assert_eq!(
        gateway_field("Invocation", "initial_credit_bytes"),
        (25, "singular TYPE_UINT64".to_owned())
    );
    assert_eq!(
        gateway_field("Invocation", "initial_credits"),
        (15, "singular TYPE_UINT32".to_owned())
    );
}

#[test]
fn a_caller_half_close_carries_the_seq_of_its_end_marker_in_field_1() {
    assert_eq!(gateway_field_names("HalfClose"), [(1, "seq".to_owned())]);
    assert_eq!(
        gateway_field("HalfClose", "seq"),
        (1, "singular TYPE_UINT64".to_owned())
    );
}

#[test]
fn a_session_half_close_carries_the_seq_of_its_end_marker_in_field_2() {
    assert_eq!(
        gateway_field_names("SessionHalfClose"),
        [(1, "ref".to_owned()), (2, "seq".to_owned())]
    );
    assert_eq!(
        gateway_field("SessionHalfClose", "seq"),
        (2, "singular TYPE_UINT64".to_owned())
    );
}

#[test]
fn a_forward_blob_written_with_the_retired_token_field_decodes_without_it_and_encodes_without_it() {
    let written_by_an_older_node = [0x1a, 3, b'e', b'y', b'J'];

    let decoded = <internal::v1::ForwardBlob as Message>::decode(&written_by_an_older_node[..])
        .expect("a retired field is skipped");

    assert_eq!(decoded, internal::v1::ForwardBlob::default());
    assert_eq!(Message::encode_to_vec(&decoded), Vec::<u8>::new());
}

#[test]
fn an_identity_keeps_every_kind_of_attribute_value_exactly_including_the_extremes_of_a_64_bit_integer()
 {
    use gateway::v1::{AttributeValue, Identity, StringList, attribute_value::Kind};

    let identity = Identity {
        id: "alice".to_owned(),
        attributes: [
            ("uid".to_owned(), Kind::IntValue(i64::MAX)),
            ("floor".to_owned(), Kind::IntValue(i64::MIN)),
            (
                "above_a_double".to_owned(),
                Kind::IntValue(9_007_199_254_740_993),
            ),
            ("admin".to_owned(), Kind::BoolValue(true)),
            ("name".to_owned(), Kind::StringValue("Alice".to_owned())),
            (
                "groups".to_owned(),
                Kind::StringListValue(StringList {
                    values: vec!["a".to_owned(), "b".to_owned()],
                }),
            ),
        ]
        .into_iter()
        .map(|(name, kind)| (name, AttributeValue { kind: Some(kind) }))
        .collect(),
        ..Identity::default()
    };

    round_trip(&identity);
}
