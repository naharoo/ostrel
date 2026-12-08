use std::time::{Duration, SystemTime};

use ostrel_auth::cel::{
    Attributes, CelCompiler, CelEnvironment, CelLimits, CelLimitsError, CompileError,
    EvaluationError, Variables,
};
use prost_reflect::{DynamicMessage, Value};

use crate::support::{client, empty_place_order, op, place_order, place_order_schema};

fn compiler_with(
    max_expression_length: usize,
    max_cost: u64,
    eval_timeout: Duration,
) -> CelCompiler {
    CelCompiler::new(CelLimits::new(max_expression_length, max_cost, eval_timeout).unwrap())
}

fn order_with_items(count: usize) -> DynamicMessage {
    let mut request = empty_place_order();
    let item = place_order().get_field_by_name("items").unwrap();
    let line_item = item.kind().as_message().unwrap().clone();
    let items = (0..count)
        .map(|position| {
            let mut entry = DynamicMessage::new(line_item.clone());
            entry.set_field_by_name("count", Value::I32(i32::try_from(position).unwrap()));
            Value::Message(entry)
        })
        .collect();
    request.set_field(&item, Value::List(items));
    request
}

fn evaluate_authz_call(
    compiler: &CelCompiler,
    source: &str,
    request: &DynamicMessage,
) -> Result<bool, EvaluationError> {
    let expression = compiler
        .compile_config_expression::<bool>(CelEnvironment::AuthzCall(place_order_schema()), source)
        .unwrap_or_else(|error| panic!("`{source}` must compile: {error}"));
    let client = client("c", &[]);
    let user = Attributes::default();
    let op = op();
    expression.evaluate(&Variables::Call {
        client: &client,
        user: &user,
        tenant: "",
        request,
        op: &op,
        now: SystemTime::UNIX_EPOCH,
    })
}

#[test]
fn limits_reject_zero_expression_length() {
    assert_eq!(
        CelLimits::new(0, 1, Duration::from_millis(1)),
        Err(CelLimitsError::ZeroMaxExpressionLength)
    );
}

#[test]
fn limits_reject_zero_cost() {
    assert_eq!(
        CelLimits::new(1, 0, Duration::from_millis(1)),
        Err(CelLimitsError::ZeroMaxCost)
    );
}

#[test]
fn limits_reject_zero_timeout() {
    assert_eq!(
        CelLimits::new(1, 1, Duration::ZERO),
        Err(CelLimitsError::ZeroEvalTimeout)
    );
}

#[test]
fn limits_expose_their_values() {
    let limits = CelLimits::new(10, 20, Duration::from_millis(30)).unwrap();
    assert_eq!(
        (
            limits.max_expression_length(),
            limits.max_cost(),
            limits.eval_timeout()
        ),
        (10, 20, Duration::from_millis(30))
    );
}

#[test]
fn expression_at_the_length_limit_is_accepted() {
    let source = "group == 'abcd'";
    let compiler = compiler_with(source.len(), 100, Duration::from_hours(1));
    assert_eq!(
        compiler
            .compile_config_expression::<bool>(CelEnvironment::AuthzServe, source)
            .unwrap()
            .source(),
        source
    );
}

#[test]
fn expression_over_the_length_limit_is_rejected() {
    let source = "group == 'abcde'";
    let compiler = compiler_with(source.len() - 1, 100, Duration::from_hours(1));
    assert_eq!(
        compiler
            .compile_config_expression::<bool>(CelEnvironment::AuthzServe, source)
            .map(drop),
        Err(CompileError::ExpressionTooLong {
            length: source.len(),
            limit: source.len() - 1
        })
    );
}

#[test]
fn expression_length_counts_bytes() {
    let source = "group == 'ä'";
    let compiler = compiler_with(source.chars().count(), 100, Duration::from_hours(1));
    assert_eq!(
        compiler
            .compile_config_expression::<bool>(CelEnvironment::AuthzServe, source)
            .map(drop),
        Err(CompileError::ExpressionTooLong {
            length: source.len(),
            limit: source.chars().count()
        })
    );
}

#[test]
fn expression_whose_single_pass_cost_is_the_limit_is_accepted() {
    let compiler = compiler_with(4096, 3, Duration::from_hours(1));
    assert_eq!(
        compiler
            .compile_config_expression::<bool>(CelEnvironment::AuthzServe, "group == 'a'")
            .unwrap()
            .source(),
        "group == 'a'"
    );
}

#[test]
fn expression_whose_single_pass_cost_exceeds_the_limit_is_rejected() {
    let compiler = compiler_with(4096, 6, Duration::from_hours(1));
    assert_eq!(
        compiler
            .compile_config_expression::<bool>(
                CelEnvironment::AuthzServe,
                "group == 'a' && group == 'b'"
            )
            .map(drop),
        Err(CompileError::CostLimitExceeded {
            estimated: 7,
            limit: 6
        })
    );
}

#[test]
fn comprehension_within_the_cost_budget_evaluates() {
    let compiler = compiler_with(4096, 1_000, Duration::from_hours(1));
    assert_eq!(
        evaluate_authz_call(
            &compiler,
            "request.items.all(i, i.count >= 0)",
            &order_with_items(3)
        ),
        Ok(true)
    );
}

#[test]
fn comprehension_exceeding_the_cost_budget_fails() {
    let compiler = compiler_with(4096, 100, Duration::from_hours(1));
    assert_eq!(
        evaluate_authz_call(
            &compiler,
            "request.items.all(i, i.count >= 0)",
            &order_with_items(100)
        ),
        Err(EvaluationError::CostLimitExceeded { limit: 100 })
    );
}

#[test]
fn cost_budget_cannot_be_absorbed_by_logical_or() {
    let compiler = compiler_with(4096, 100, Duration::from_hours(1));
    assert_eq!(
        evaluate_authz_call(
            &compiler,
            "request.items.all(i, i.count >= 0) || true",
            &order_with_items(100)
        ),
        Err(EvaluationError::CostLimitExceeded { limit: 100 })
    );
}

#[test]
fn evaluation_running_past_the_timeout_fails() {
    let compiler = compiler_with(4096, u64::MAX, Duration::from_millis(1));
    assert_eq!(
        evaluate_authz_call(
            &compiler,
            "request.items.all(a, request.items.all(b, a.count + b.count >= 0))",
            &order_with_items(3_000)
        ),
        Err(EvaluationError::Timeout {
            limit: Duration::from_millis(1)
        })
    );
}

#[test]
fn limits_convert_from_the_config_defaults() {
    let limits = CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap();
    assert_eq!(
        (
            limits.max_expression_length(),
            limits.max_cost(),
            limits.eval_timeout()
        ),
        (4096, 100_000, Duration::from_millis(10))
    );
}

#[test]
fn limits_from_config_reject_zero_expression_length() {
    let config = ostrel_config::CelLimitsConfig {
        max_expression_length: 0,
        ..ostrel_config::CelLimitsConfig::default()
    };
    assert_eq!(
        CelLimits::try_from(&config),
        Err(CelLimitsError::ZeroMaxExpressionLength)
    );
}

#[test]
fn limits_from_config_reject_zero_cost() {
    let config = ostrel_config::CelLimitsConfig {
        max_cost: 0,
        ..ostrel_config::CelLimitsConfig::default()
    };
    assert_eq!(
        CelLimits::try_from(&config),
        Err(CelLimitsError::ZeroMaxCost)
    );
}

#[test]
fn limits_from_config_reject_zero_timeout() {
    let config = ostrel_config::CelLimitsConfig {
        eval_timeout: ostrel_config::ConfigDuration::ZERO,
        ..ostrel_config::CelLimitsConfig::default()
    };
    assert_eq!(
        CelLimits::try_from(&config),
        Err(CelLimitsError::ZeroEvalTimeout)
    );
}
