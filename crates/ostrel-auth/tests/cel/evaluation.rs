use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use ostrel_auth::cel::{
    AttributeValue, Attributes, CallIdentity, CallerIdentity, CelEnvironment, Claims,
    EvaluationError, EvaluationFailureEffect, ExpressionResult, RequestSchema, VariableSet,
    Variables,
};
use prost_reflect::{DynamicMessage, MapKey, Value};
use serde_json::json;

use crate::support::{
    PLACE_ORDER_OP, attributes, client, compiler, empty_place_order, group, message_descriptor, op,
    place_order, place_order_schema, text,
};

fn call<T: ExpressionResult>(source: &str, request: &DynamicMessage) -> Result<T, EvaluationError> {
    call_with(
        source,
        request,
        &Attributes::default(),
        SystemTime::UNIX_EPOCH,
    )
}

fn call_with<T: ExpressionResult>(
    source: &str,
    request: &DynamicMessage,
    user: &Attributes,
    now: SystemTime,
) -> Result<T, EvaluationError> {
    let expression = compiler()
        .compile_config_expression::<T>(CelEnvironment::AuthzCall(place_order_schema()), source)
        .unwrap_or_else(|error| panic!("`{source}` must compile: {error}"));
    let client = client("billing", &[("customer", "c-1")]);
    let op = op();
    expression.evaluate(&Variables::Call {
        client: &client,
        user,
        tenant: "acme",
        request,
        op: &op,
        now,
    })
}

fn claims(value: serde_json::Value) -> Claims {
    let serde_json::Value::Object(map) = value else {
        panic!("claims must be a JSON object")
    };
    Claims::new(map)
}

fn attribute(source: &str, claims: &Claims) -> Result<AttributeValue, EvaluationError> {
    compiler()
        .compile_config_expression::<AttributeValue>(CelEnvironment::AttributeMapping, source)
        .unwrap_or_else(|error| panic!("`{source}` must compile: {error}"))
        .evaluate(&Variables::Claims { claims })
}

fn order(fields: &[(&str, Value)]) -> DynamicMessage {
    let mut request = empty_place_order();
    for (name, value) in fields {
        request.set_field_by_name(name, value.clone());
    }
    request
}

fn message(full_name: &str, fields: &[(&str, Value)]) -> Value {
    let mut message = DynamicMessage::new(message_descriptor(full_name));
    for (name, value) in fields {
        message.set_field_by_name(name, value.clone());
    }
    Value::Message(message)
}

#[test]
fn authz_rule_compares_request_fields_with_identities() {
    let request = order(&[("customer_id", Value::String("c-1".to_owned()))]);
    assert_eq!(
        call::<bool>(
            "request.customer_id == client.labels['customer'] && tenant == 'acme'",
            &request
        ),
        Ok(true)
    );
}

#[test]
fn authz_rule_sees_op_identity() {
    assert_eq!(
        call::<bool>(
            "op.service == 'Orders' && op.method == 'PlaceOrder'",
            &empty_place_order()
        ),
        Ok(true)
    );
}

#[test]
fn unset_scalar_fields_read_as_their_default() {
    assert_eq!(
        call::<bool>(
            "request.quantity == 0 && request.customer_id == '' && !request.express",
            &empty_place_order()
        ),
        Ok(true)
    );
}

#[test]
fn unset_message_field_is_absent() {
    assert_eq!(
        call::<bool>("has(request.shipping)", &empty_place_order()),
        Ok(false)
    );
}

#[test]
fn reading_through_an_unset_message_field_is_a_missing_value() {
    assert!(matches!(
        call::<bool>("request.shipping.city == 'x'", &empty_place_order()),
        Err(EvaluationError::MissingValue { .. })
    ));
}

#[test]
fn set_message_field_is_present_and_readable() {
    let request = order(&[(
        "shipping",
        message(
            "acme.orders.v1.Address",
            &[("city", Value::String("Yerevan".to_owned()))],
        ),
    )]);
    assert_eq!(
        call::<bool>(
            "has(request.shipping) && request.shipping.city == 'Yerevan'",
            &request
        ),
        Ok(true)
    );
}

#[test]
fn explicit_presence_scalar_is_absent_until_set() {
    assert_eq!(
        call::<bool>("has(request.coupon)", &empty_place_order()),
        Ok(false)
    );
    let request = order(&[("coupon", Value::String(String::new()))]);
    assert_eq!(
        call::<bool>("has(request.coupon) && request.coupon == ''", &request),
        Ok(true)
    );
}

#[test]
fn oneof_member_is_present_only_when_chosen() {
    let request = order(&[("card_token", Value::String("tok".to_owned()))]);
    assert_eq!(
        call::<bool>(
            "has(request.card_token) && !has(request.invoice_ref)",
            &request
        ),
        Ok(true)
    );
}

#[test]
fn enum_reads_as_its_number() {
    let request = order(&[("priority", Value::EnumNumber(1))]);
    assert_eq!(call::<bool>("request.priority == 1", &request), Ok(true));
}

#[test]
fn scalar_kinds_convert_to_their_cel_types() {
    let request = order(&[
        ("quantity", Value::I64(-3)),
        ("batch", Value::U32(7)),
        ("discount", Value::F64(0.25)),
        ("signature", Value::Bytes(b"sig".to_vec().into())),
        ("express", Value::Bool(true)),
    ]);
    assert_eq!(
        call::<bool>(
            "request.quantity == -3 && request.batch == 7u && request.discount == 0.25 \
             && request.signature == b'sig' && request.express",
            &request
        ),
        Ok(true)
    );
}

#[test]
fn repeated_and_map_fields_convert_to_lists_and_maps() {
    let mut tags = HashMap::new();
    tags.insert(
        MapKey::String("env".to_owned()),
        Value::String("prod".to_owned()),
    );
    let mut by_position = HashMap::new();
    by_position.insert(
        MapKey::I32(1),
        message(
            "acme.orders.v1.LineItem",
            &[("sku", Value::String("s".to_owned()))],
        ),
    );
    let request = order(&[
        (
            "notes",
            Value::List(vec![
                Value::String("a".to_owned()),
                Value::String("b".to_owned()),
            ]),
        ),
        ("tags", Value::Map(tags)),
        ("items_by_position", Value::Map(by_position)),
    ]);
    assert_eq!(
        call::<bool>(
            "request.notes == ['a', 'b'] && request.tags.env == 'prod' && request.items_by_position[1].sku == 's'",
            &request
        ),
        Ok(true)
    );
}

#[test]
fn unset_repeated_and_map_fields_are_empty() {
    assert_eq!(
        call::<bool>(
            "size(request.items) == 0 && size(request.tags) == 0",
            &empty_place_order()
        ),
        Ok(true)
    );
}

#[test]
fn timestamp_and_duration_fields_compare_with_now_and_durations() {
    let request = order(&[
        (
            "requested_at",
            message("google.protobuf.Timestamp", &[("seconds", Value::I64(100))]),
        ),
        (
            "hold_for",
            message("google.protobuf.Duration", &[("seconds", Value::I64(90))]),
        ),
    ]);
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(200);
    assert_eq!(
        call_with::<bool>(
            "request.requested_at < now && now - request.requested_at == duration('100s') \
             && request.hold_for == duration('90s')",
            &request,
            &Attributes::default(),
            now
        ),
        Ok(true)
    );
}

#[test]
fn user_attributes_of_every_kind_are_readable() {
    let user = attributes(&[
        ("subject", text("alice")),
        (
            "roles",
            AttributeValue::StringList(vec!["admin".to_owned()]),
        ),
        ("verified", AttributeValue::Bool(true)),
        ("level", AttributeValue::Int(3)),
    ]);
    assert_eq!(
        call_with::<bool>(
            "user.subject == 'alice' && 'admin' in user.roles && user.verified && user.level == 3",
            &empty_place_order(),
            &user,
            SystemTime::UNIX_EPOCH
        ),
        Ok(true)
    );
}

#[test]
fn absent_user_attribute_is_a_missing_value() {
    assert!(matches!(
        call::<bool>("user.subject == 'alice'", &empty_place_order()),
        Err(EvaluationError::MissingValue { .. })
    ));
}

#[test]
fn type_errors_at_runtime_are_evaluation_failures() {
    assert!(matches!(
        call::<bool>(
            "request.quantity + request.customer_id == 1",
            &empty_place_order()
        ),
        Err(EvaluationError::Failed { .. })
    ));
}

#[test]
fn claims_convert_from_json() {
    let claims = claims(json!({
        "sub": "system:serviceaccount:payments:billing",
        "realm_access": {"roles": ["admin", "viewer"]},
        "email_verified": true,
        "level": 3,
        "big": 18_446_744_073_709_551_615_u64,
        "ratio": 0.5,
        "nothing": null
    }));
    assert_eq!(
        attribute("claims.sub", &claims),
        Ok(text("system:serviceaccount:payments:billing"))
    );
    assert_eq!(
        attribute("claims.realm_access.roles", &claims),
        Ok(AttributeValue::StringList(vec![
            "admin".to_owned(),
            "viewer".to_owned()
        ]))
    );
    assert_eq!(
        attribute("claims.email_verified", &claims),
        Ok(AttributeValue::Bool(true))
    );
    assert_eq!(
        attribute("claims.level", &claims),
        Ok(AttributeValue::Int(3))
    );
    assert_eq!(
        attribute("claims.big == 18446744073709551615u", &claims),
        Ok(AttributeValue::Bool(true))
    );
    assert_eq!(
        attribute("claims.ratio == 0.5", &claims),
        Ok(AttributeValue::Bool(true))
    );
    assert_eq!(
        attribute("claims.nothing == null", &claims),
        Ok(AttributeValue::Bool(true))
    );
    assert_eq!(
        attribute("claims.sub.split(':')", &claims),
        Ok(AttributeValue::StringList(
            ["system", "serviceaccount", "payments", "billing"]
                .map(str::to_owned)
                .to_vec()
        ))
    );
}

#[test]
fn attribute_of_an_unsupported_type_is_rejected_at_runtime() {
    let claims = claims(json!({"ratio": 0.5}));
    assert_eq!(
        attribute("claims.ratio", &claims),
        Err(EvaluationError::UnexpectedResultType {
            expected: ostrel_auth::cel::ResultType::Attribute,
            found: "double".to_owned()
        })
    );
}

#[test]
fn attribute_list_with_a_non_string_element_is_rejected_at_runtime() {
    let claims = claims(json!({"mixed": ["a", 1]}));
    assert_eq!(
        attribute("claims.mixed", &claims),
        Err(EvaluationError::UnexpectedResultType {
            expected: ostrel_auth::cel::ResultType::Attribute,
            found: "list".to_owned()
        })
    );
}

#[test]
fn string_expression_with_a_non_string_result_is_rejected_at_runtime() {
    let user = attributes(&[("tenant", AttributeValue::Bool(true))]);
    let expression = compiler()
        .compile_config_expression::<String>(CelEnvironment::Tenant, "user.tenant")
        .unwrap();
    let client = client("c", &[]);
    assert_eq!(
        expression.evaluate(&Variables::Tenancy {
            client: &client,
            user: &user
        }),
        Err(EvaluationError::UnexpectedResultType {
            expected: ostrel_auth::cel::ResultType::String,
            found: "bool".to_owned()
        })
    );
}

#[test]
fn serve_rule_sees_group() {
    let expression = compiler()
        .compile_config_expression::<bool>(
            CelEnvironment::AuthzServe,
            "group == 'tenant-' + client.labels.tenant",
        )
        .unwrap();
    let client = client("worker", &[("tenant", "acme")]);
    let op = op();
    assert_eq!(
        expression.evaluate(&Variables::Serve {
            client: &client,
            op: &op,
            group: &group("tenant-acme"),
            now: SystemTime::UNIX_EPOCH
        }),
        Ok(true)
    );
}

#[test]
fn cancel_rule_sees_call_and_caller() {
    let default_cancel = "(caller.client.id != \"\" && caller.client.id == call.client_id) \
                          || (caller.scope != \"\" && caller.scope == call.scope)";
    let expression = compiler()
        .compile_config_expression::<bool>(CelEnvironment::AuthzCancel, default_cancel)
        .unwrap();
    let call = CallIdentity {
        id: CALL_ID.parse().unwrap(),
        op: op(),
        tenant: String::new(),
        scope: "user:iss|alice".to_owned(),
        client_id: "other".to_owned(),
        user_issuer: String::new(),
        user_subject: String::new(),
    };
    let caller = CallerIdentity {
        client: client("billing", &[]),
        user: Attributes::default(),
        tenant: String::new(),
        scope: "user:iss|alice".to_owned(),
    };
    let op = op();
    assert_eq!(
        expression.evaluate(&Variables::Cancel {
            call: &call,
            caller: &caller,
            op: &op,
            now: SystemTime::UNIX_EPOCH
        }),
        Ok(true)
    );
}

#[test]
fn control_role_sees_control_attributes() {
    let expression = compiler()
        .compile_config_expression::<bool>(
            CelEnvironment::ControlRole,
            "'ostrel-admins' in control.groups",
        )
        .unwrap();
    let control = attributes(&[(
        "groups",
        AttributeValue::StringList(vec!["ostrel-admins".to_owned()]),
    )]);
    assert_eq!(
        expression.evaluate(&Variables::Control {
            control: &control,
            now: SystemTime::UNIX_EPOCH
        }),
        Ok(true)
    );
}

#[test]
fn variables_of_another_environment_are_rejected() {
    let expression = compiler()
        .compile_config_expression::<String>(CelEnvironment::Tenant, "'t'")
        .unwrap();
    let claims = claims(json!({}));
    assert_eq!(
        expression.evaluate(&Variables::Claims { claims: &claims }),
        Err(EvaluationError::VariablesMismatch {
            expected: VariableSet::Tenancy,
            provided: VariableSet::Claims
        })
    );
}

#[test]
fn request_of_another_message_type_is_rejected() {
    let other = DynamicMessage::new(message_descriptor("acme.orders.v1.CancelOrderRequest"));
    assert_eq!(
        call::<bool>("true", &other),
        Err(EvaluationError::RequestTypeMismatch {
            expected: "acme.orders.v1.PlaceOrderRequest".to_owned(),
            provided: "acme.orders.v1.CancelOrderRequest".to_owned()
        })
    );
}

#[test]
fn request_of_any_type_is_accepted_when_compiled_without_schema() {
    let expression = compiler()
        .compile_config_expression::<bool>(
            CelEnvironment::AuthzCall(RequestSchema::Unavailable),
            "tenant == 'acme'",
        )
        .unwrap();
    let other = DynamicMessage::new(message_descriptor("acme.orders.v1.CancelOrderRequest"));
    let client = client("c", &[]);
    let user = Attributes::default();
    let op = op();
    assert_eq!(
        expression.evaluate(&Variables::Call {
            client: &client,
            user: &user,
            tenant: "acme",
            request: &other,
            op: &op,
            now: SystemTime::UNIX_EPOCH
        }),
        Ok(true)
    );
}

#[test]
fn evaluation_failure_effects_follow_the_environment() {
    let schema = || RequestSchema::Message(place_order());
    let cases = [
        (
            CelEnvironment::AuthzCall(schema()),
            EvaluationFailureEffect::Deny,
        ),
        (CelEnvironment::AuthzServe, EvaluationFailureEffect::Deny),
        (CelEnvironment::AuthzCancel, EvaluationFailureEffect::Deny),
        (
            CelEnvironment::Scope,
            EvaluationFailureEffect::RejectInvalidArgument,
        ),
        (
            CelEnvironment::GroupTarget(schema()),
            EvaluationFailureEffect::RejectInvalidArgument,
        ),
        (
            CelEnvironment::QuotaKey(schema()),
            EvaluationFailureEffect::RejectInvalidArgument,
        ),
        (
            CelEnvironment::Tenant,
            EvaluationFailureEffect::RejectInvalidArgument,
        ),
        (
            CelEnvironment::AttributeMapping,
            EvaluationFailureEffect::AttributeAbsent,
        ),
        (
            CelEnvironment::FederationCondition,
            EvaluationFailureEffect::RejectClientAssertion,
        ),
        (
            CelEnvironment::FederationClientId,
            EvaluationFailureEffect::RejectClientAssertion,
        ),
        (CelEnvironment::ControlRole, EvaluationFailureEffect::Deny),
        (
            CelEnvironment::RegistryOwnership,
            EvaluationFailureEffect::Deny,
        ),
    ];
    for (environment, effect) in cases {
        assert_eq!(
            environment.evaluation_failure_effect(),
            effect,
            "{environment:?}"
        );
    }
}

#[test]
fn compilers_and_compiled_expressions_are_shareable_across_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ostrel_auth::cel::CelCompiler>();
    assert_send_sync::<ostrel_auth::cel::CompiledExpression<bool>>();
    assert_send_sync::<ostrel_auth::cel::CompiledExpression<String>>();
    assert_send_sync::<ostrel_auth::cel::CompiledExpression<AttributeValue>>();
}

const CALL_ID: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

#[test]
fn op_variable_exposes_the_op_id_and_its_parts() {
    let request = empty_place_order();
    assert_eq!(
        call::<bool>(
            &format!(
                "op.id == '{PLACE_ORDER_OP}' && op.package == 'acme.orders.v1' \
                 && op.service == 'Orders' && op.method == 'PlaceOrder'"
            ),
            &request
        ),
        Ok(true)
    );
}

#[test]
fn call_variable_exposes_call_id_and_op_id_as_text() {
    let expression = compiler()
        .compile_config_expression::<bool>(
            CelEnvironment::AuthzCancel,
            &format!(
                "call.id == '{CALL_ID}' && call.op == '{PLACE_ORDER_OP}' && call.tenant == 'acme' \
                      && call.user_issuer == 'https://kc' && call.user_subject == 'alice'"
            ),
        )
        .unwrap();
    let call = CallIdentity {
        id: CALL_ID.parse().unwrap(),
        op: op(),
        tenant: "acme".to_owned(),
        scope: String::new(),
        client_id: String::new(),
        user_issuer: "https://kc".to_owned(),
        user_subject: "alice".to_owned(),
    };
    let caller = CallerIdentity::default();
    let op = op();
    assert_eq!(
        expression.evaluate(&Variables::Cancel {
            call: &call,
            caller: &caller,
            op: &op,
            now: SystemTime::UNIX_EPOCH
        }),
        Ok(true)
    );
}

#[test]
fn serve_rule_sees_the_group_name_as_text() {
    let expression = compiler()
        .compile_config_expression::<bool>(CelEnvironment::AuthzServe, "group == 'eu-west.1'")
        .unwrap();
    let client = client("worker", &[]);
    let op = op();
    assert_eq!(
        expression.evaluate(&Variables::Serve {
            client: &client,
            op: &op,
            group: &group("eu-west.1"),
            now: SystemTime::UNIX_EPOCH
        }),
        Ok(true)
    );
}
