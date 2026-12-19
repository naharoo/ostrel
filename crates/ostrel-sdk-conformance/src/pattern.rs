//! The language of the patterns a scenario matches the frames, headers and results of a run against, and of
//! the templates it builds the frames and commands it sends from.
//!
//! A pattern is JSON. A literal matches an equal value. An object names the fields it cares about and ignores
//! the others. A string `"$name"` captures the value there, or requires the value it captured before. An object
//! with the one key `$operator` is an operator: `$any`, `$absent`, `$uuid`, `$regex`, the relations `$eq`,
//! `$ne`, `$lt`, `$le`, `$gt`, `$ge` (of numbers and durations, against a literal or a `"$name"`), `$one_of`,
//! `$lacks`, `$csv_set`, `$csv_superset`, `$exact`, `$each`, `$len`, `$set` and `$utf8`. `"$$text"` is the literal `"$text"`.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use serde_json::{Map, Value};

const ROOT: &str = "$";

/// What a scenario captured so far: each name is bound once, to the value it first matched.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Captures {
    bound: BTreeMap<String, Value>,
}

impl Captures {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.bound.get(name)
    }

    /// Binds `name` to `value` unless it is bound, and says whether `value` is what `name` is bound to.
    pub fn bind(&mut self, name: &str, value: &Value) -> bool {
        self.bound
            .entry(name.to_owned())
            .or_insert_with(|| value.clone())
            == value
    }
}

/// A pattern that cannot be read: it is refused when the scenario is loaded, never while it runs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatternError {
    #[error("at `{path}`: `{name}` is no operator")]
    UnknownOperator { path: String, name: String },
    #[error("at `{path}`: an operator stands alone in its object")]
    OperatorBesideKeys { path: String },
    #[error("at `{path}`: the regular expression does not compile: {reason}")]
    BadRegex { path: String, reason: String },
    #[error("at `{path}`: `{name}` takes {wants}")]
    BadOperand {
        path: String,
        name: String,
        wants: &'static str,
    },
}

/// Why a value does not match a pattern, and where.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("at `{path}`: {reason}")]
pub struct Mismatch {
    path: String,
    reason: String,
}

/// A template that cannot be filled.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SubstitutionError {
    #[error("the capture ${name} is not bound")]
    Unbound { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Relation {
    fn of(operator: &str) -> Option<Self> {
        match operator {
            "$eq" => Some(Self::Eq),
            "$ne" => Some(Self::Ne),
            "$lt" => Some(Self::Lt),
            "$le" => Some(Self::Le),
            "$gt" => Some(Self::Gt),
            "$ge" => Some(Self::Ge),
            _ => None,
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }

    fn holds(self, ordering: std::cmp::Ordering) -> bool {
        use std::cmp::Ordering::{Equal, Greater, Less};
        match self {
            Self::Eq => ordering == Equal,
            Self::Ne => ordering != Equal,
            Self::Lt => ordering == Less,
            Self::Le => ordering != Greater,
            Self::Gt => ordering == Greater,
            Self::Ge => ordering != Less,
        }
    }
}

/// A number the JSON mapping writes as a number or as a string, or a duration it writes as `1.5s`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quantity {
    Count(i128),
    Span(i128),
}

impl Quantity {
    fn of(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => number
                .as_i64()
                .map(i128::from)
                .or_else(|| number.as_u64().map(i128::from))
                .map(Self::Count),
            Value::String(text) => Self::of_text(text),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
        }
    }

    fn of_text(text: &str) -> Option<Self> {
        if let Some(seconds) = text.strip_suffix('s') {
            let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
            if fraction.len() > 9 || !fraction.bytes().all(|digit| digit.is_ascii_digit()) {
                return None;
            }
            let negative = whole.starts_with('-');
            let whole: i128 = whole.parse().ok()?;
            let padded = format!("{fraction:0<9}");
            let nanos: i128 = padded.parse().ok()?;
            let signed = if negative { -nanos } else { nanos };
            return Some(Self::Span(whole * 1_000_000_000 + signed));
        }
        text.parse::<i128>().ok().map(Self::Count)
    }

    fn compare(self, other: Self) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (Self::Count(left), Self::Count(right)) | (Self::Span(left), Self::Span(right)) => {
                Some(left.cmp(&right))
            }
            (Self::Count(_), Self::Span(_)) | (Self::Span(_), Self::Count(_)) => None,
        }
    }
}

#[derive(Debug, Clone)]
enum Operand {
    Literal(Value),
    Capture(String),
}

#[derive(Debug, Clone)]
enum Node {
    Literal(Value),
    Capture(String),
    Object(BTreeMap<String, Node>),
    Array(Vec<Node>),
    Any,
    Absent,
    Uuid,
    Regex(Regex),
    Lacks(String),
    Relation(Relation, Operand),
    OneOf(Vec<Value>),
    CsvSet(Vec<String>),
    CsvSuperset(Vec<String>),
    Exact(BTreeMap<String, Node>),
    Each(Box<Node>),
    Len(usize),
    Set(Vec<Node>, Value),
}

/// A checked pattern.
#[derive(Debug, Clone)]
pub struct Pattern(Node);

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        format!("{:?}", self.0) == format!("{:?}", other.0)
    }
}

fn field_path(parent: &str, name: &str) -> String {
    if parent == ROOT {
        name.to_owned()
    } else {
        format!("{parent}.{name}")
    }
}

fn index_path(parent: &str, index: usize) -> String {
    if parent == ROOT {
        format!("[{index}]")
    } else {
        format!("{parent}[{index}]")
    }
}

fn name_of_capture(text: &str) -> Option<&str> {
    let name = text.strip_prefix('$')?;
    let mut characters = name.chars();
    let first = characters.next()?;
    (first.is_ascii_alphabetic() || first == '_')
        .then_some(name)
        .filter(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

fn literal_text(text: &str) -> Value {
    Value::String(
        text.strip_prefix("$$")
            .map_or_else(|| text.to_owned(), |rest| format!("${rest}")),
    )
}

fn bad_operand(path: &str, name: &str, wants: &'static str) -> PatternError {
    PatternError::BadOperand {
        path: path.to_owned(),
        name: name.to_owned(),
        wants,
    }
}

fn compile(value: &Value, path: &str) -> Result<Node, PatternError> {
    match value {
        Value::String(text) => Ok(match name_of_capture(text) {
            Some(name) => Node::Capture(name.to_owned()),
            None => Node::Literal(literal_text(text)),
        }),
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(Node::Literal(value.clone())),
        Value::Array(elements) => elements
            .iter()
            .enumerate()
            .map(|(index, element)| compile(element, &index_path(path, index)))
            .collect::<Result<_, _>>()
            .map(Node::Array),
        Value::Object(fields) => compile_object(fields, path),
    }
}

fn compile_object(fields: &Map<String, Value>, path: &str) -> Result<Node, PatternError> {
    let mut operators = fields.keys().filter(|key| key.starts_with('$'));
    let Some(operator) = operators.next() else {
        return compile_fields(fields, path).map(Node::Object);
    };
    if fields.len() > 1 {
        return Err(PatternError::OperatorBesideKeys {
            path: path.to_owned(),
        });
    }
    let operand = fields.get(operator).unwrap_or(&Value::Null);
    compile_operator(operator, operand, path)
}

fn compile_fields(
    fields: &Map<String, Value>,
    path: &str,
) -> Result<BTreeMap<String, Node>, PatternError> {
    fields
        .iter()
        .map(|(name, value)| Ok((name.clone(), compile(value, &field_path(path, name))?)))
        .collect()
}

fn texts(operand: &Value) -> Option<Vec<String>> {
    operand
        .as_array()?
        .iter()
        .map(|entry| entry.as_str().map(str::to_owned))
        .collect()
}

fn compile_operator(operator: &str, operand: &Value, path: &str) -> Result<Node, PatternError> {
    if let Some(relation) = Relation::of(operator) {
        let operand = match operand {
            Value::String(text) => name_of_capture(text).map_or_else(
                || Operand::Literal(literal_text(text)),
                |name| Operand::Capture(name.to_owned()),
            ),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_)) => Operand::Literal(other.clone()),
        };
        return Ok(Node::Relation(relation, operand));
    }
    match operator {
        "$any" => Ok(Node::Any),
        "$absent" => Ok(Node::Absent),
        "$uuid" => Ok(Node::Uuid),
        "$regex" => {
            let text = operand
                .as_str()
                .ok_or_else(|| bad_operand(path, operator, "a string"))?;
            Regex::new(text)
                .map(Node::Regex)
                .map_err(|error| PatternError::BadRegex {
                    path: path.to_owned(),
                    reason: error.to_string(),
                })
        }
        "$lacks" => operand
            .as_str()
            .map(|text| Node::Lacks(text.to_owned()))
            .ok_or_else(|| bad_operand(path, operator, "a string")),
        "$one_of" => operand
            .as_array()
            .map(|values| Node::OneOf(values.clone()))
            .ok_or_else(|| bad_operand(path, operator, "an array")),
        "$csv_set" => texts(operand)
            .map(|entries| Node::CsvSet(sorted(entries)))
            .ok_or_else(|| bad_operand(path, operator, "an array of strings")),
        "$csv_superset" => texts(operand)
            .map(|entries| Node::CsvSuperset(sorted(entries)))
            .ok_or_else(|| bad_operand(path, operator, "an array of strings")),
        "$exact" => operand
            .as_object()
            .ok_or_else(|| bad_operand(path, operator, "an object"))
            .and_then(|fields| compile_fields(fields, path))
            .map(Node::Exact),
        "$each" => compile(operand, path).map(|node| Node::Each(Box::new(node))),
        "$set" => operand
            .as_array()
            .ok_or_else(|| bad_operand(path, operator, "an array"))
            .and_then(|elements| {
                elements
                    .iter()
                    .enumerate()
                    .map(|(index, element)| compile(element, &index_path(path, index)))
                    .collect::<Result<Vec<_>, _>>()
            })
            .map(|nodes| Node::Set(nodes, operand.clone())),
        "$len" => operand
            .as_u64()
            .and_then(|length| usize::try_from(length).ok())
            .map(Node::Len)
            .ok_or_else(|| bad_operand(path, operator, "a count")),
        "$utf8" => operand
            .as_str()
            .map(|text| Node::Literal(Value::String(STANDARD.encode(text))))
            .ok_or_else(|| bad_operand(path, operator, "a string")),
        _ => Err(PatternError::UnknownOperator {
            path: path.to_owned(),
            name: operator.to_owned(),
        }),
    }
}

fn sorted(mut entries: Vec<String>) -> Vec<String> {
    entries.sort();
    entries
}

fn shown(value: &Value) -> String {
    value.to_string()
}

struct Matching<'a> {
    captures: &'a mut Captures,
}

impl Pattern {
    pub fn parse(value: &Value) -> Result<Self, PatternError> {
        compile(value, ROOT).map(Self)
    }

    /// Matches `actual`, binding the names the pattern captures when, and only when, all of it matches.
    pub fn matches(&self, actual: &Value, captures: &mut Captures) -> Result<(), Mismatch> {
        let mut scratch = captures.clone();
        Matching {
            captures: &mut scratch,
        }
        .node(&self.0, Some(actual), ROOT)?;
        *captures = scratch;
        Ok(())
    }
}

fn mismatch(path: &str, reason: impl Into<String>) -> Mismatch {
    Mismatch {
        path: path.to_owned(),
        reason: reason.into(),
    }
}

impl Matching<'_> {
    fn node(&mut self, node: &Node, actual: Option<&Value>, path: &str) -> Result<(), Mismatch> {
        if let Node::Absent = node {
            return match actual {
                None | Some(Value::Null) => Ok(()),
                Some(present) => Err(mismatch(
                    path,
                    format!("expected the field to be absent, got {}", shown(present)),
                )),
            };
        }
        let Some(actual) = actual else {
            return Err(mismatch(path, Self::wanted_but_missing(node)));
        };
        match node {
            Node::Literal(expected) => Self::literal(expected, actual, path),
            Node::Capture(name) => self.capture(name, actual, path),
            Node::Object(fields) => self.fields(fields, actual, path),
            Node::Array(elements) => self.array(elements, actual, path),
            Node::Any | Node::Absent => Ok(()),
            Node::Uuid => Self::uuid(actual, path),
            Node::Regex(expression) => self.regex(expression, actual, path),
            Node::Lacks(text) => Self::lacks(text, actual, path),
            Node::Relation(relation, operand) => self.relation(*relation, operand, actual, path),
            Node::OneOf(values) => {
                if values.contains(actual) {
                    Ok(())
                } else {
                    Err(mismatch(
                        path,
                        format!(
                            "expected one of {}, got {}",
                            shown(&Value::Array(values.clone())),
                            shown(actual)
                        ),
                    ))
                }
            }
            Node::CsvSet(entries) => Self::csv(entries, actual, path, false),
            Node::CsvSuperset(entries) => Self::csv(entries, actual, path, true),
            Node::Exact(fields) => self.exact(fields, actual, path),
            Node::Each(element) => self.each(element, actual, path),
            Node::Set(elements, written) => self.set(elements, written, actual, path),
            Node::Len(length) => {
                let elements = actual.as_array().map_or(0, Vec::len);
                if actual.is_array() && elements == *length {
                    Ok(())
                } else {
                    Err(mismatch(
                        path,
                        format!("expected {length} elements, got {}", elements_of(actual)),
                    ))
                }
            }
        }
    }

    fn wanted_but_missing(node: &Node) -> String {
        match node {
            Node::Literal(expected) => {
                format!("expected {}, the field is missing", shown(expected))
            }
            Node::Capture(_)
            | Node::Object(_)
            | Node::Array(_)
            | Node::Any
            | Node::Absent
            | Node::Uuid
            | Node::Regex(_)
            | Node::Lacks(_)
            | Node::Relation(..)
            | Node::OneOf(_)
            | Node::CsvSet(_)
            | Node::CsvSuperset(_)
            | Node::Exact(_)
            | Node::Each(_)
            | Node::Len(_)
            | Node::Set(..) => "expected a value, the field is missing".to_owned(),
        }
    }

    fn literal(expected: &Value, actual: &Value, path: &str) -> Result<(), Mismatch> {
        if expected == actual {
            Ok(())
        } else {
            Err(mismatch(
                path,
                format!("expected {}, got {}", shown(expected), shown(actual)),
            ))
        }
    }

    fn capture(&mut self, name: &str, actual: &Value, path: &str) -> Result<(), Mismatch> {
        if self.captures.bind(name, actual) {
            return Ok(());
        }
        let bound = self.captures.get(name).map_or_else(String::new, shown);
        Err(mismatch(
            path,
            format!(
                "expected the value of ${name} ({bound}), got {}",
                shown(actual)
            ),
        ))
    }

    fn fields(
        &mut self,
        fields: &BTreeMap<String, Node>,
        actual: &Value,
        path: &str,
    ) -> Result<(), Mismatch> {
        let Some(object) = actual.as_object() else {
            return Err(mismatch(
                path,
                format!("expected an object, got {}", shown(actual)),
            ));
        };
        for (name, node) in fields {
            self.node(node, object.get(name), &field_path(path, name))?;
        }
        Ok(())
    }

    fn array(&mut self, elements: &[Node], actual: &Value, path: &str) -> Result<(), Mismatch> {
        let Some(values) = actual.as_array() else {
            return Err(mismatch(
                path,
                format!("expected an array, got {}", shown(actual)),
            ));
        };
        if values.len() != elements.len() {
            return Err(mismatch(
                path,
                format!("expected {} elements, got {}", elements.len(), values.len()),
            ));
        }
        for (index, (node, value)) in elements.iter().zip(values).enumerate() {
            self.node(node, Some(value), &index_path(path, index))?;
        }
        Ok(())
    }

    fn uuid(actual: &Value, path: &str) -> Result<(), Mismatch> {
        let is_uuid = actual
            .as_str()
            .is_some_and(|text| text.len() == 36 && uuid::Uuid::parse_str(text).is_ok());
        if is_uuid {
            Ok(())
        } else {
            Err(mismatch(
                path,
                format!("expected a UUID, got {}", shown(actual)),
            ))
        }
    }

    fn lacks(text: &str, actual: &Value, path: &str) -> Result<(), Mismatch> {
        if actual.as_str().is_some_and(|actual| !actual.contains(text)) {
            return Ok(());
        }
        Err(mismatch(
            path,
            format!("expected a string without {text:?}, got {}", shown(actual)),
        ))
    }

    fn regex(&mut self, expression: &Regex, actual: &Value, path: &str) -> Result<(), Mismatch> {
        let found = actual.as_str().and_then(|text| expression.captures(text));
        let Some(found) = found else {
            return Err(mismatch(
                path,
                format!(
                    "expected a string matching /{}/, got {}",
                    expression.as_str(),
                    shown(actual)
                ),
            ));
        };
        for name in expression.capture_names().flatten() {
            let Some(group) = found.name(name) else {
                continue;
            };
            let value = Value::String(group.as_str().to_owned());
            self.capture(name, &value, path)?;
        }
        Ok(())
    }

    fn relation(
        &self,
        relation: Relation,
        operand: &Operand,
        actual: &Value,
        path: &str,
    ) -> Result<(), Mismatch> {
        let expected = match operand {
            Operand::Literal(value) => value.clone(),
            Operand::Capture(name) => self
                .captures
                .get(name)
                .cloned()
                .ok_or_else(|| mismatch(path, format!("the capture ${name} is not bound")))?,
        };
        let incomparable = || {
            mismatch(
                path,
                format!("cannot compare {} with {}", shown(&expected), shown(actual)),
            )
        };
        let holds = match (Quantity::of(actual), Quantity::of(&expected)) {
            (Some(held), Some(wanted)) => {
                relation.holds(held.compare(wanted).ok_or_else(incomparable)?)
            }
            (None, _) | (_, None) if matches!(relation, Relation::Eq | Relation::Ne) => {
                (actual == &expected) == (relation == Relation::Eq)
            }
            (None, _) | (_, None) => return Err(incomparable()),
        };
        if holds {
            Ok(())
        } else {
            Err(mismatch(
                path,
                format!(
                    "expected a value {} {}, got {}",
                    relation.symbol(),
                    shown(&expected),
                    shown(actual)
                ),
            ))
        }
    }

    fn csv(
        expected: &[String],
        actual: &Value,
        path: &str,
        superset: bool,
    ) -> Result<(), Mismatch> {
        let entries: Vec<String> = actual.as_str().map_or_else(Vec::new, |text| {
            text.split(',')
                .map(|entry| entry.trim().to_owned())
                .collect()
        });
        let held: BTreeSet<&String> = entries.iter().collect();
        let holds = if superset {
            expected.iter().all(|entry| held.contains(entry))
        } else {
            sorted(entries.clone()) == expected
        };
        if holds {
            return Ok(());
        }
        let wanted = expected.join(",");
        let reason = if superset {
            format!("expected at least {{{wanted}}}, got {}", shown(actual))
        } else {
            format!("expected the set {{{wanted}}}, got {}", shown(actual))
        };
        Err(mismatch(path, reason))
    }

    fn exact(
        &mut self,
        fields: &BTreeMap<String, Node>,
        actual: &Value,
        path: &str,
    ) -> Result<(), Mismatch> {
        let Some(object) = actual.as_object() else {
            return Err(mismatch(
                path,
                format!("expected an object, got {}", shown(actual)),
            ));
        };
        let held: BTreeSet<&String> = object.keys().collect();
        let wanted: BTreeSet<&String> = fields.keys().collect();
        if held != wanted {
            return Err(mismatch(
                path,
                format!(
                    "expected exactly the keys [{}], got [{}]",
                    join(&wanted),
                    join(&held)
                ),
            ));
        }
        self.fields(fields, actual, path)
    }

    fn set(
        &mut self,
        elements: &[Node],
        written: &Value,
        actual: &Value,
        path: &str,
    ) -> Result<(), Mismatch> {
        let Some(values) = actual.as_array() else {
            return Err(mismatch(
                path,
                format!("expected an array, got {}", shown(actual)),
            ));
        };
        if values.len() != elements.len() {
            return Err(mismatch(
                path,
                format!("expected {} elements, got {}", elements.len(), values.len()),
            ));
        }
        let mut taken = vec![false; values.len()];
        match Self::pair(elements, values, &mut taken, self.captures, path) {
            Some(bound) => {
                *self.captures = bound;
                Ok(())
            }
            None => Err(mismatch(
                path,
                format!(
                    "expected the elements {} in any order, got {}",
                    shown(written),
                    shown(actual)
                ),
            )),
        }
    }

    /// The captures once every pattern of `elements` is paired with a distinct, untaken value, trying the
    /// values in order and backing out of a pairing that leaves a later pattern without one.
    fn pair(
        elements: &[Node],
        values: &[Value],
        taken: &mut [bool],
        captures: &Captures,
        path: &str,
    ) -> Option<Captures> {
        let Some((element, rest)) = elements.split_first() else {
            return Some(captures.clone());
        };
        for (index, value) in values.iter().enumerate() {
            if taken.get(index).copied().unwrap_or(true) {
                continue;
            }
            let mut trial = captures.clone();
            let paired = Matching {
                captures: &mut trial,
            }
            .node(element, Some(value), path)
            .is_ok();
            if !paired {
                continue;
            }
            if let Some(slot) = taken.get_mut(index) {
                *slot = true;
            }
            if let Some(bound) = Self::pair(rest, values, taken, &trial, path) {
                return Some(bound);
            }
            if let Some(slot) = taken.get_mut(index) {
                *slot = false;
            }
        }
        None
    }

    fn each(&mut self, element: &Node, actual: &Value, path: &str) -> Result<(), Mismatch> {
        let Some(values) = actual.as_array() else {
            return Err(mismatch(
                path,
                format!("expected an array, got {}", shown(actual)),
            ));
        };
        for (index, value) in values.iter().enumerate() {
            self.node(element, Some(value), &index_path(path, index))?;
        }
        Ok(())
    }
}

fn join(keys: &BTreeSet<&String>) -> String {
    keys.iter()
        .map(|key| key.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn elements_of(value: &Value) -> String {
    value
        .as_array()
        .map_or_else(|| shown(value), |elements| elements.len().to_string())
}

/// `template` with each `"$name"` replaced by what `captures` bound, each `{"$utf8": text}` by the base64 of
/// `text` and each `"$$text"` by `"$text"`.
pub fn substitute(template: &Value, captures: &Captures) -> Result<Value, SubstitutionError> {
    match template {
        Value::String(text) => match name_of_capture(text) {
            Some(name) => captures
                .get(name)
                .cloned()
                .ok_or_else(|| SubstitutionError::Unbound {
                    name: name.to_owned(),
                }),
            None => Ok(literal_text(text)),
        },
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(template.clone()),
        Value::Array(elements) => elements
            .iter()
            .map(|element| substitute(element, captures))
            .collect::<Result<_, _>>()
            .map(Value::Array),
        Value::Object(fields) => {
            if let (1, Some(text)) = (fields.len(), fields.get("$utf8").and_then(Value::as_str)) {
                return Ok(Value::String(STANDARD.encode(text)));
            }
            fields
                .iter()
                .map(|(name, value)| Ok((name.clone(), substitute(value, captures)?)))
                .collect::<Result<Map<_, _>, _>>()
                .map(Value::Object)
        }
    }
}

#[cfg(test)]
#[path = "pattern_test.rs"]
mod pattern_test;
