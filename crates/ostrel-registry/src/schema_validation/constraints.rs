use std::cmp::Ordering;

use prost_reflect::bytes::Bytes;
use prost_reflect::{DynamicMessage, MapKey, ReflectMessage as _, Value};

use super::rules::{
    FieldPlan, LengthRules, MessagePlans, Number, NumberRules, StringRules, TypedRules,
};
use crate::op_policy::NonEmpty;

/// A payload field that breaks one of its `buf.validate` rules.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field}: {message} ({rule})")]
pub struct ConstraintViolation {
    /// The field's path in the payload, by protobuf field names: `id`, `meta.request_id`, `lines[2].sku`,
    /// `by_key[k].sku`.
    pub field: String,
    /// The rule as protovalidate names it: `required`, `string.min_len`, `int32.gt`, …
    pub rule: String,
    pub message: String,
}

/// Every violation of a payload; never empty.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{violations}")]
pub struct ConstraintViolations {
    violations: NonEmpty<ConstraintViolation>,
}

impl ConstraintViolations {
    /// `None` when `violations` is empty.
    pub(crate) fn new(violations: Vec<ConstraintViolation>) -> Option<Self> {
        NonEmpty::new(violations).map(|violations| Self { violations })
    }

    /// Never empty, in field order, depth first.
    pub fn as_slice(&self) -> &[ConstraintViolation] {
        self.violations.as_slice()
    }
}

/// The violations of `message` and of every message it holds.
pub(super) fn violations(
    plans: &MessagePlans,
    message: &DynamicMessage,
) -> Vec<ConstraintViolation> {
    let mut found = Vec::new();
    check_message(plans, message, None, &mut found);
    found
}

fn check_message(
    plans: &MessagePlans,
    message: &DynamicMessage,
    path: Option<&str>,
    found: &mut Vec<ConstraintViolation>,
) {
    for plan in plans
        .get(message.descriptor().full_name())
        .into_iter()
        .flatten()
    {
        let field = path.map_or_else(
            || plan.field.name().to_owned(),
            |path| format!("{path}.{}", plan.field.name()),
        );
        check_field(plans, plan, message, &field, found);
    }
}

fn check_field(
    plans: &MessagePlans,
    plan: &FieldPlan,
    message: &DynamicMessage,
    field: &str,
    found: &mut Vec<ConstraintViolation>,
) {
    let present = message.has_field(&plan.field);
    let mut report = |rule: String, text: String| {
        found.push(ConstraintViolation {
            field: field.to_owned(),
            rule,
            message: text,
        });
    };
    if plan.required && !present {
        report("required".to_owned(), "value is required".to_owned());
    }
    if !present && plan.field.supports_presence() {
        return;
    }
    let value = message.get_field(&plan.field);
    match &plan.rules {
        TypedRules::None => {}
        TypedRules::String(rules) => {
            check_string(rules, value.as_str().unwrap_or_default(), &mut report);
        }
        TypedRules::Bytes(rules) => {
            let length = value.as_bytes().map_or(0, Bytes::len);
            check_length(*rules, length, "bytes", "bytes", &mut report);
        }
        TypedRules::Number(rules) => check_number(rules, Number::of(&value), &mut report),
        TypedRules::Enum { defined_only } => {
            let undefined = value.as_enum_number().is_some_and(|number| {
                plan.field
                    .kind()
                    .as_enum()
                    .is_some_and(|enumeration| enumeration.get_value(number).is_none())
            });
            if *defined_only && undefined {
                report(
                    "enum.defined_only".to_owned(),
                    "value must be one of the defined enum values".to_owned(),
                );
            }
        }
        TypedRules::Repeated(rules) => {
            let items = value.as_list().map_or(0, <[Value]>::len);
            check_items(*rules, items, &mut report);
        }
    }
    check_nested(plans, &value, field, found);
}

fn check_nested(
    plans: &MessagePlans,
    value: &Value,
    field: &str,
    found: &mut Vec<ConstraintViolation>,
) {
    if let Value::Message(nested) = value {
        check_message(plans, nested, Some(field), found);
    } else if let Value::List(items) = value {
        for (index, item) in items.iter().enumerate() {
            if let Value::Message(nested) = item {
                check_message(plans, nested, Some(&format!("{field}[{index}]")), found);
            }
        }
    } else if let Value::Map(entries) = value {
        let mut keys: Vec<&MapKey> = entries.keys().collect();
        keys.sort();
        for key in keys {
            if let Some(Value::Message(nested)) = entries.get(key) {
                check_message(
                    plans,
                    nested,
                    Some(&format!("{field}[{}]", key_text(key))),
                    found,
                );
            }
        }
    }
}

fn key_text(key: &MapKey) -> String {
    match key {
        MapKey::Bool(key) => key.to_string(),
        MapKey::I32(key) => key.to_string(),
        MapKey::I64(key) => key.to_string(),
        MapKey::U32(key) => key.to_string(),
        MapKey::U64(key) => key.to_string(),
        MapKey::String(key) => key.clone(),
    }
}

fn check_string(rules: &StringRules, text: &str, report: &mut impl FnMut(String, String)) {
    check_length(
        rules.lengths,
        text.chars().count(),
        "string",
        "characters",
        report,
    );
    if let Some(pattern) = &rules.pattern
        && !pattern.is_match(text)
    {
        report(
            "string.pattern".to_owned(),
            format!("value does not match regex pattern `{}`", pattern.as_str()),
        );
    }
    if !rules.in_list.is_empty() && !rules.in_list.iter().any(|allowed| allowed == text) {
        report(
            "string.in".to_owned(),
            format!("value must be in list [{}]", rules.in_list.join(", ")),
        );
    }
    if rules.not_in.iter().any(|forbidden| forbidden == text) {
        report(
            "string.not_in".to_owned(),
            format!("value must not be in list [{}]", rules.not_in.join(", ")),
        );
    }
}

fn check_length(
    rules: LengthRules,
    length: usize,
    type_name: &str,
    unit: &str,
    report: &mut impl FnMut(String, String),
) {
    let length = u64::try_from(length).unwrap_or(u64::MAX);
    if let Some(min) = rules.min
        && length < min
    {
        report(
            format!("{type_name}.min_len"),
            format!("value length must be at least {min} {unit}"),
        );
    }
    if let Some(max) = rules.max
        && length > max
    {
        report(
            format!("{type_name}.max_len"),
            format!("value length must be at most {max} {unit}"),
        );
    }
}

fn check_items(rules: LengthRules, items: usize, report: &mut impl FnMut(String, String)) {
    let items = u64::try_from(items).unwrap_or(u64::MAX);
    if let Some(min) = rules.min
        && items < min
    {
        report(
            "repeated.min_items".to_owned(),
            format!("value must contain at least {min} item(s)"),
        );
    }
    if let Some(max) = rules.max
        && items > max
    {
        report(
            "repeated.max_items".to_owned(),
            format!("value must contain at most {max} item(s)"),
        );
    }
}

/// A value that is no number satisfies no bound.
fn check_number(
    rules: &NumberRules,
    value: Option<Number>,
    report: &mut impl FnMut(String, String),
) {
    let bounds = [
        (
            rules.gt,
            "gt",
            "greater than",
            Ordering::is_gt as fn(Ordering) -> bool,
        ),
        (
            rules.gte,
            "gte",
            "greater than or equal to",
            Ordering::is_ge,
        ),
        (rules.lt, "lt", "less than", Ordering::is_lt),
        (rules.lte, "lte", "less than or equal to", Ordering::is_le),
    ];
    for (bound, name, relation, holds) in bounds {
        if let Some(bound) = bound
            && !value
                .and_then(|value| compare(value, bound))
                .is_some_and(holds)
        {
            report(
                format!("{}.{name}", rules.type_name),
                format!("value must be {relation} {bound}"),
            );
        }
    }
    if let Some(constant) = rules.constant
        && !value
            .and_then(|value| compare(value, constant))
            .is_some_and(Ordering::is_eq)
    {
        report(
            format!("{}.const", rules.type_name),
            format!("value must equal {constant}"),
        );
    }
}

/// How `value` compares with `bound`; `None` when either is NaN, which satisfies no bound.
fn compare(value: Number, bound: Number) -> Option<Ordering> {
    match (value, bound) {
        (Number::Int(value), Number::Int(bound)) => Some(value.cmp(&bound)),
        (Number::Float(value), Number::Float(bound)) => value.partial_cmp(&bound),
        (Number::Int(value), Number::Float(bound)) => as_float(value).partial_cmp(&bound),
        (Number::Float(value), Number::Int(bound)) => value.partial_cmp(&as_float(bound)),
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "an integer is compared with a float bound only when a contract mixes them, and the nearest float is the comparison protovalidate makes"
)]
fn as_float(number: i128) -> f64 {
    number as f64
}

#[cfg(test)]
#[path = "constraints_test.rs"]
mod constraints_test;
