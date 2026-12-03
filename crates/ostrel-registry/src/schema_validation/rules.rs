use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use prost_reflect::{
    DynamicMessage, ExtensionDescriptor, FieldDescriptor, Kind, MessageDescriptor, Value,
};
use regex::Regex;

use crate::contract_descriptor::ElementPath;
use crate::op_policy::NonEmpty;

const FIELD_RULES: &str = "buf.validate.field";
const MESSAGE_RULES: &str = "buf.validate.message";
const ONEOF_RULES: &str = "buf.validate.oneof";

const NUMBER_TYPES: [&str; 12] = [
    "float", "double", "int32", "int64", "uint32", "uint64", "sint32", "sint64", "fixed32",
    "fixed64", "sfixed32", "sfixed64",
];

/// A `buf.validate` rule outside the enforced subset, which is not enforced.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, thiserror::Error)]
#[error("{path}: buf.validate rule {rule} is not enforced and is ignored")]
pub struct IgnoredValidateRule {
    /// The field, message or oneof carrying the rule.
    pub path: ElementPath,
    /// The rule as protovalidate names it: `cel`, `string.prefix`, `map`, `message.cel`, `oneof.required`, …
    pub rule: String,
}

/// A `buf.validate` rule of the enforced subset that cannot be enforced as written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {kind}")]
pub struct ValidateRuleError {
    pub path: ElementPath,
    pub kind: ValidateRuleErrorKind,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidateRuleErrorKind {
    #[error("buf.validate pattern `{pattern}` does not compile: {reason}")]
    InvalidPattern { pattern: String, reason: String },
    #[error("buf.validate {rules} rules on a {field_type} field")]
    RulesForAnotherType { rules: String, field_type: String },
}

/// Every rule of a message type that cannot be enforced; never empty.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{errors}")]
pub struct ValidateRuleErrors {
    errors: NonEmpty<ValidateRuleError>,
}

impl ValidateRuleErrors {
    /// `None` when `errors` is empty.
    pub(crate) fn new(errors: Vec<ValidateRuleError>) -> Option<Self> {
        NonEmpty::new(errors).map(|errors| Self { errors })
    }

    /// Never empty, in element path order.
    pub fn as_slice(&self) -> &[ValidateRuleError] {
        self.errors.as_slice()
    }
}

/// The enforced rules of every field, by message full name.
pub(super) type MessagePlans = BTreeMap<String, Vec<FieldPlan>>;

#[derive(Debug, Clone)]
pub(super) struct FieldPlan {
    pub(super) field: FieldDescriptor,
    pub(super) required: bool,
    pub(super) rules: TypedRules,
}

#[derive(Debug, Clone)]
pub(super) enum TypedRules {
    None,
    String(StringRules),
    Bytes(LengthRules),
    Number(NumberRules),
    Enum { defined_only: bool },
    Repeated(LengthRules),
}

#[derive(Debug, Clone, Default)]
pub(super) struct StringRules {
    pub(super) lengths: LengthRules,
    pub(super) pattern: Option<Regex>,
    pub(super) in_list: Vec<String>,
    pub(super) not_in: Vec<String>,
}

/// Bounds on a length: characters of a string, bytes of a `bytes`, items of a repeated field.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct LengthRules {
    pub(super) min: Option<u64>,
    pub(super) max: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct NumberRules {
    /// The rules' protovalidate type name, which names each rule (`int32.gt`).
    pub(super) type_name: String,
    pub(super) gt: Option<Number>,
    pub(super) gte: Option<Number>,
    pub(super) lt: Option<Number>,
    pub(super) lte: Option<Number>,
    pub(super) constant: Option<Number>,
}

/// A numeric field value or bound: every integer type fits an `i128`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Number {
    Int(i128),
    Float(f64),
}

impl Number {
    pub(super) fn of(value: &Value) -> Option<Self> {
        match value {
            Value::I32(number) => Some(Self::Int(i128::from(*number))),
            Value::I64(number) => Some(Self::Int(i128::from(*number))),
            Value::U32(number) => Some(Self::Int(i128::from(*number))),
            Value::U64(number) => Some(Self::Int(i128::from(*number))),
            Value::F32(number) => Some(Self::Float(f64::from(*number))),
            Value::F64(number) => Some(Self::Float(*number)),
            Value::Bool(_)
            | Value::String(_)
            | Value::Bytes(_)
            | Value::EnumNumber(_)
            | Value::Message(_)
            | Value::List(_)
            | Value::Map(_) => None,
        }
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(number) => number.fmt(f),
            Self::Float(number) => number.fmt(f),
        }
    }
}

/// What reading the `buf.validate` rules of a message type and every type it reaches yields.
pub(super) struct ReadRules {
    pub(super) plans: MessagePlans,
    pub(super) ignored: Vec<IgnoredValidateRule>,
}

/// The rules of `root` and of every message type its fields reach, transitively.
pub(super) fn read_rules(root: &MessageDescriptor) -> Result<ReadRules, ValidateRuleErrors> {
    let pool = root.parent_pool();
    let extensions = Extensions {
        field: pool.get_extension_by_name(FIELD_RULES),
        message: pool.get_extension_by_name(MESSAGE_RULES),
        oneof: pool.get_extension_by_name(ONEOF_RULES),
    };
    let mut reader = Reader {
        extensions,
        plans: MessagePlans::new(),
        ignored: Vec::new(),
        errors: Vec::new(),
    };
    let mut pending = VecDeque::from([root.clone()]);
    while let Some(message) = pending.pop_front() {
        if reader.plans.contains_key(message.full_name()) {
            continue;
        }
        let plan = reader.message_plan(&message);
        pending.extend(plan.iter().filter_map(|field| nested_message(&field.field)));
        reader.plans.insert(message.full_name().to_owned(), plan);
    }
    let Reader {
        plans,
        mut ignored,
        mut errors,
        ..
    } = reader;
    errors.sort_by(|left, right| left.path.cmp(&right.path));
    if let Some(errors) = ValidateRuleErrors::new(errors) {
        return Err(errors);
    }
    ignored.sort();
    ignored.dedup();
    Ok(ReadRules { plans, ignored })
}

/// The message type a field holds: its own, a repeated field's items', or a map's values'.
fn nested_message(field: &FieldDescriptor) -> Option<MessageDescriptor> {
    let message = field.kind().as_message()?.clone();
    if field.is_map() {
        message.map_entry_value_field().kind().as_message().cloned()
    } else {
        Some(message)
    }
}

struct Extensions {
    field: Option<ExtensionDescriptor>,
    message: Option<ExtensionDescriptor>,
    oneof: Option<ExtensionDescriptor>,
}

struct Reader {
    extensions: Extensions,
    plans: MessagePlans,
    ignored: Vec<IgnoredValidateRule>,
    errors: Vec<ValidateRuleError>,
}

impl Reader {
    fn message_plan(&mut self, message: &MessageDescriptor) -> Vec<FieldPlan> {
        if let Some(rules) = rules_of(&message.options(), self.extensions.message.as_ref()) {
            self.ignore_all(&rules, "message", &ElementPath::message(message));
        }
        for oneof in message.oneofs().filter(|oneof| !oneof.is_synthetic()) {
            if let Some(rules) = rules_of(&oneof.options(), self.extensions.oneof.as_ref()) {
                self.ignore_all(&rules, "oneof", &ElementPath::oneof(&oneof));
            }
        }
        message
            .fields()
            .map(|field| self.field_plan(field))
            .collect()
    }

    fn field_plan(&mut self, field: FieldDescriptor) -> FieldPlan {
        let mut plan = FieldPlan {
            field,
            required: false,
            rules: TypedRules::None,
        };
        let Some(rules) = rules_of(&plan.field.options(), self.extensions.field.as_ref()) else {
            return plan;
        };
        let path = ElementPath::field(&plan.field);
        for (rule, value) in rules.fields() {
            let name = rule.name();
            if name == "required" {
                plan.required = value.as_bool().unwrap_or(false);
            } else if is_enforced_type(name) {
                plan.rules = value.as_message().map_or(TypedRules::None, |typed| {
                    self.typed_rules(&plan.field, name, typed, &path)
                });
            } else {
                self.ignore(&path, name.to_owned());
            }
        }
        plan
    }

    fn typed_rules(
        &mut self,
        field: &FieldDescriptor,
        type_name: &str,
        rules: &DynamicMessage,
        path: &ElementPath,
    ) -> TypedRules {
        let field_type = field_type_name(field);
        if !rules_fit(type_name, field) {
            self.errors.push(ValidateRuleError {
                path: path.clone(),
                kind: ValidateRuleErrorKind::RulesForAnotherType {
                    rules: type_name.to_owned(),
                    field_type,
                },
            });
            return TypedRules::None;
        }
        match type_name {
            "string" => TypedRules::String(self.string_rules(rules, path)),
            "bytes" => TypedRules::Bytes(self.length_rules(rules, "bytes", path)),
            "enum" => TypedRules::Enum {
                defined_only: self.enum_rules(rules, path),
            },
            "repeated" => TypedRules::Repeated(self.item_rules(rules, path)),
            number_type => TypedRules::Number(self.number_rules(rules, number_type, path)),
        }
    }

    fn string_rules(&mut self, rules: &DynamicMessage, path: &ElementPath) -> StringRules {
        let mut string = StringRules::default();
        for (rule, value) in rules.fields() {
            match rule.name() {
                "min_len" => string.lengths.min = value.as_u64(),
                "max_len" => string.lengths.max = value.as_u64(),
                "pattern" => {
                    string.pattern = self.pattern(value.as_str().unwrap_or_default(), path);
                }
                "in" => string.in_list = strings(value),
                "not_in" => string.not_in = strings(value),
                other => self.ignore(path, format!("string.{other}")),
            }
        }
        string
    }

    fn length_rules(
        &mut self,
        rules: &DynamicMessage,
        type_name: &str,
        path: &ElementPath,
    ) -> LengthRules {
        let mut lengths = LengthRules::default();
        for (rule, value) in rules.fields() {
            match rule.name() {
                "min_len" => lengths.min = value.as_u64(),
                "max_len" => lengths.max = value.as_u64(),
                other => self.ignore(path, format!("{type_name}.{other}")),
            }
        }
        lengths
    }

    fn item_rules(&mut self, rules: &DynamicMessage, path: &ElementPath) -> LengthRules {
        let mut items = LengthRules::default();
        for (rule, value) in rules.fields() {
            match rule.name() {
                "min_items" => items.min = value.as_u64(),
                "max_items" => items.max = value.as_u64(),
                other => self.ignore(path, format!("repeated.{other}")),
            }
        }
        items
    }

    fn enum_rules(&mut self, rules: &DynamicMessage, path: &ElementPath) -> bool {
        let mut defined_only = false;
        for (rule, value) in rules.fields() {
            match rule.name() {
                "defined_only" => defined_only = value.as_bool().unwrap_or(false),
                other => self.ignore(path, format!("enum.{other}")),
            }
        }
        defined_only
    }

    fn number_rules(
        &mut self,
        rules: &DynamicMessage,
        type_name: &str,
        path: &ElementPath,
    ) -> NumberRules {
        let mut number = NumberRules {
            type_name: type_name.to_owned(),
            ..NumberRules::default()
        };
        for (rule, value) in rules.fields() {
            let bound = Number::of(value);
            match rule.name() {
                "gt" => number.gt = bound,
                "gte" => number.gte = bound,
                "lt" => number.lt = bound,
                "lte" => number.lte = bound,
                "const" => number.constant = bound,
                other => self.ignore(path, format!("{type_name}.{other}")),
            }
        }
        number
    }

    fn pattern(&mut self, pattern: &str, path: &ElementPath) -> Option<Regex> {
        Regex::new(pattern)
            .inspect_err(|error| {
                self.errors.push(ValidateRuleError {
                    path: path.clone(),
                    kind: ValidateRuleErrorKind::InvalidPattern {
                        pattern: pattern.to_owned(),
                        reason: error.to_string(),
                    },
                });
            })
            .ok()
    }

    fn ignore_all(&mut self, rules: &DynamicMessage, scope: &str, path: &ElementPath) {
        for (rule, _) in rules.fields() {
            self.ignore(path, format!("{scope}.{}", rule.name()));
        }
    }

    fn ignore(&mut self, path: &ElementPath, rule: String) {
        self.ignored.push(IgnoredValidateRule {
            path: path.clone(),
            rule,
        });
    }
}

/// The `buf.validate` rules an options message holds under `extension`, when it holds any.
fn rules_of(
    options: &DynamicMessage,
    extension: Option<&ExtensionDescriptor>,
) -> Option<DynamicMessage> {
    let extension = extension?;
    if !options.has_extension(extension) {
        return None;
    }
    options.get_extension(extension).as_message().cloned()
}

fn is_enforced_type(name: &str) -> bool {
    matches!(name, "string" | "bytes" | "enum" | "repeated") || NUMBER_TYPES.contains(&name)
}

/// Whether rules of `type_name` apply to `field`: `repeated` rules to a repeated field, the others to a singular
/// field of their own type.
fn rules_fit(type_name: &str, field: &FieldDescriptor) -> bool {
    if field.is_list() {
        return type_name == "repeated";
    }
    !field.is_map() && type_name == singular_type_name(&field.kind())
}

fn singular_type_name(kind: &Kind) -> String {
    match kind {
        Kind::Double => "double".to_owned(),
        Kind::Float => "float".to_owned(),
        Kind::Int32 => "int32".to_owned(),
        Kind::Int64 => "int64".to_owned(),
        Kind::Uint32 => "uint32".to_owned(),
        Kind::Uint64 => "uint64".to_owned(),
        Kind::Sint32 => "sint32".to_owned(),
        Kind::Sint64 => "sint64".to_owned(),
        Kind::Fixed32 => "fixed32".to_owned(),
        Kind::Fixed64 => "fixed64".to_owned(),
        Kind::Sfixed32 => "sfixed32".to_owned(),
        Kind::Sfixed64 => "sfixed64".to_owned(),
        Kind::Bool => "bool".to_owned(),
        Kind::String => "string".to_owned(),
        Kind::Bytes => "bytes".to_owned(),
        Kind::Enum(_) => "enum".to_owned(),
        Kind::Message(message) => message.full_name().to_owned(),
    }
}

/// The type of `field` as an error message shows it: `int64`, `repeated string`, `map`, a message's full name.
fn field_type_name(field: &FieldDescriptor) -> String {
    if field.is_map() {
        "map".to_owned()
    } else if field.is_list() {
        format!("repeated {}", singular_type_name(&field.kind()))
    } else {
        singular_type_name(&field.kind())
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_list()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
#[path = "rules_test.rs"]
mod rules_test;
