use cel::common::ast::{
    CallExpr, ComprehensionExpr, EntryExpr, Expr, LiteralValue, SelectExpr, operators,
};
use cel::{IdedExpr, TypeRegistry};

use super::environment::{CelEnvironment, RequestSchema, Variable};
use super::error::CompileError;
use super::functions::{CallStyle, FunctionCatalogue};
use super::shape::{ObjectShape, Shape};

/// Operators whose result is a bool whatever their operands.
const BOOL_OPERATORS: [&str; 11] = [
    operators::LOGICAL_AND,
    operators::LOGICAL_OR,
    operators::LOGICAL_NOT,
    operators::EQUALS,
    operators::NOT_EQUALS,
    operators::LESS,
    operators::LESS_EQUALS,
    operators::GREATER,
    operators::GREATER_EQUALS,
    operators::IN,
    operators::NOT_STRICTLY_FALSE,
];

/// Arithmetic operators, whose result has their operands' shape when all operands share one.
const ARITHMETIC_OPERATORS: [&str; 6] = [
    operators::ADD,
    operators::SUBSTRACT,
    operators::MULTIPLY,
    operators::DIVIDE,
    operators::MODULO,
    operators::NEGATE,
];

/// Walks a parsed expression and infers the [`Shape`] of its result, rejecting references the environment cannot
/// satisfy: unknown variables, fields that do not exist on the request message or an identity, selections and
/// indexes into values that have no fields, and functions that do not exist with that arity.
pub(crate) struct Checker<'a> {
    environment: &'a CelEnvironment,
    functions: &'a FunctionCatalogue,
    types: &'a TypeRegistry,
    locals: Vec<(String, Shape)>,
}

impl<'a> Checker<'a> {
    pub(crate) fn new(
        environment: &'a CelEnvironment,
        functions: &'a FunctionCatalogue,
        types: &'a TypeRegistry,
    ) -> Self {
        Self {
            environment,
            functions,
            types,
            locals: Vec::new(),
        }
    }

    pub(crate) fn check(&mut self, expression: &IdedExpr) -> Result<Shape, CompileError> {
        match &expression.expr {
            Expr::Unspecified => Err(CompileError::Syntax {
                message: "empty expression".to_owned(),
            }),
            Expr::Literal(literal) => Ok(literal_shape(literal)),
            Expr::Ident(name) => self.identifier(name),
            Expr::Select(select) => self.select(select),
            Expr::Call(call) => self.call(call),
            Expr::List(list) => {
                if !list.optional_indices.is_empty() {
                    return Err(optional_syntax());
                }
                let elements = list
                    .elements
                    .iter()
                    .map(|element| self.check(element))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Shape::List(Box::new(Shape::common(elements))))
            }
            Expr::Map(map) => {
                let mut keys = Vec::with_capacity(map.entries.len());
                let mut values = Vec::with_capacity(map.entries.len());
                for entry in &map.entries {
                    match &entry.expr {
                        EntryExpr::MapEntry(entry) if !entry.optional => {
                            keys.push(self.check(&entry.key)?);
                            values.push(self.check(&entry.value)?);
                        }
                        EntryExpr::MapEntry(_) | EntryExpr::StructField(_) => {
                            return Err(optional_syntax());
                        }
                    }
                }
                Ok(Shape::Map(
                    Box::new(Shape::common(keys)),
                    Box::new(Shape::common(values)),
                ))
            }
            Expr::Struct(construction) => Err(CompileError::MessageConstruction {
                type_name: construction.type_name.clone(),
            }),
            Expr::Comprehension(comprehension) => self.comprehension(comprehension),
        }
    }

    fn identifier(&self, name: &str) -> Result<Shape, CompileError> {
        if let Some((_, shape)) = self.locals.iter().rev().find(|(local, _)| local == name) {
            return Ok(shape.clone());
        }
        if let Some(variable) = self.environment.variable_set().variable_named(name) {
            return self.variable_shape(variable);
        }
        if *self.environment == CelEnvironment::Scope && name == Variable::Request.name() {
            return Err(CompileError::RequestInIdentityOnlyScope);
        }
        if self.types.find_type(name).is_some() {
            return Ok(Shape::Type);
        }
        Err(CompileError::UnknownVariable {
            name: name.to_owned(),
        })
    }

    fn is_bound(&self, name: &str) -> bool {
        self.locals.iter().any(|(local, _)| local == name)
            || self
                .environment
                .variable_set()
                .variable_named(name)
                .is_some()
    }

    fn variable_shape(&self, variable: Variable) -> Result<Shape, CompileError> {
        Ok(match variable {
            Variable::Claims | Variable::User | Variable::Control => Shape::string_map(Shape::Dyn),
            Variable::Client => Shape::Object(ObjectShape::Client),
            Variable::Op => Shape::Object(ObjectShape::Op),
            Variable::Call => Shape::Object(ObjectShape::Call),
            Variable::Caller => Shape::Object(ObjectShape::Caller),
            Variable::Tenant | Variable::Group => Shape::String,
            Variable::Now => Shape::Timestamp,
            Variable::Request => match self.environment.request_schema() {
                Some(RequestSchema::Message(message)) => Shape::Message(message.clone()),
                Some(RequestSchema::Unavailable) | None => {
                    return Err(CompileError::RequestSchemaUnavailable);
                }
            },
        })
    }

    fn select(&mut self, select: &SelectExpr) -> Result<Shape, CompileError> {
        let operand = self.check(&select.operand)?;
        let field = field_of(&operand, &select.field, &select.operand)?;
        Ok(if select.test { Shape::Bool } else { field })
    }

    fn call(&mut self, call: &CallExpr) -> Result<Shape, CompileError> {
        let name = call.func_name.as_str();
        if name == operators::INDEX {
            return self.index(call);
        }
        if name == operators::OPT_INDEX || name == operators::OPT_SELECT {
            return Err(optional_syntax());
        }
        if BOOL_OPERATORS.contains(&name) {
            self.check_all(&call.args)?;
            return Ok(Shape::Bool);
        }
        if ARITHMETIC_OPERATORS.contains(&name) {
            return Ok(Shape::common(self.check_all(&call.args)?));
        }
        if name == operators::CONDITIONAL {
            let shapes = self.check_all(&call.args)?;
            return Ok(Shape::common(shapes.into_iter().skip(1)));
        }
        self.function(call)
    }

    fn function(&mut self, call: &CallExpr) -> Result<Shape, CompileError> {
        let arguments = call.args.len();
        let Some(target) = call.target.as_deref() else {
            let result = self
                .functions
                .resolve(&call.func_name, CallStyle::Global, arguments)?;
            self.check_all(&call.args)?;
            return Ok(result);
        };
        if let Some(namespace) = self.namespace_of(target) {
            let qualified = format!("{namespace}.{}", call.func_name);
            let result = self
                .functions
                .resolve(&qualified, CallStyle::Global, arguments)?;
            self.check_all(&call.args)?;
            return Ok(result);
        }
        let result = self
            .functions
            .resolve(&call.func_name, CallStyle::Receiver, arguments)?;
        self.check(target)?;
        self.check_all(&call.args)?;
        Ok(result)
    }

    /// The dotted name a call target spells when it does not start at a bound variable: `optional` in
    /// `optional.none()` names a function namespace, not a value.
    fn namespace_of(&self, target: &IdedExpr) -> Option<String> {
        let mut segments = Vec::new();
        let mut expression = target;
        loop {
            match &expression.expr {
                Expr::Ident(root) => {
                    if self.is_bound(root) {
                        return None;
                    }
                    segments.push(root.as_str());
                    segments.reverse();
                    return Some(segments.join("."));
                }
                Expr::Select(select) if !select.test => {
                    segments.push(select.field.as_str());
                    expression = &select.operand;
                }
                Expr::Unspecified
                | Expr::Call(_)
                | Expr::Comprehension(_)
                | Expr::List(_)
                | Expr::Literal(_)
                | Expr::Map(_)
                | Expr::Select(_)
                | Expr::Struct(_) => return None,
            }
        }
    }

    fn index(&mut self, call: &CallExpr) -> Result<Shape, CompileError> {
        let [operand_expression, key_expression] = call.args.as_slice() else {
            return Err(CompileError::Syntax {
                message: "index needs an operand and a key".to_owned(),
            });
        };
        let operand = self.check(operand_expression)?;
        let key = self.check(key_expression)?;
        let invalid = || CompileError::InvalidIndex {
            path: path_of(operand_expression),
            operand: operand.name(),
        };
        match &operand {
            Shape::Dyn => Ok(Shape::Dyn),
            Shape::List(element) if matches!(key, Shape::Int | Shape::Uint | Shape::Dyn) => {
                Ok((**element).clone())
            }
            Shape::Map(_, value) => Ok((**value).clone()),
            Shape::Object(object) => {
                if let Expr::Literal(LiteralValue::String(field)) = &key_expression.expr {
                    object
                        .field(field.inner())
                        .ok_or_else(|| CompileError::UnknownField {
                            path: path_of(operand_expression),
                            field: field.inner().to_owned(),
                        })
                } else {
                    Ok(Shape::Dyn)
                }
            }
            Shape::List(_)
            | Shape::Bool
            | Shape::Int
            | Shape::Uint
            | Shape::Double
            | Shape::String
            | Shape::Bytes
            | Shape::Null
            | Shape::Timestamp
            | Shape::Duration
            | Shape::Type
            | Shape::Message(_) => Err(invalid()),
        }
    }

    fn comprehension(&mut self, comprehension: &ComprehensionExpr) -> Result<Shape, CompileError> {
        let range = self.check(&comprehension.iter_range)?;
        let (first, second) = match &range {
            Shape::Dyn => (Shape::Dyn, Shape::Dyn),
            Shape::List(element) => match comprehension.iter_var2 {
                Some(_) => (Shape::Int, (**element).clone()),
                None => ((**element).clone(), Shape::Dyn),
            },
            Shape::Map(key, value) => ((**key).clone(), (**value).clone()),
            Shape::Object(_) => (Shape::String, Shape::Dyn),
            Shape::Bool
            | Shape::Int
            | Shape::Uint
            | Shape::Double
            | Shape::String
            | Shape::Bytes
            | Shape::Null
            | Shape::Timestamp
            | Shape::Duration
            | Shape::Type
            | Shape::Message(_) => {
                return Err(CompileError::NotIterable {
                    path: path_of(&comprehension.iter_range),
                    operand: range.name(),
                });
            }
        };
        let accumulator = self.check(&comprehension.accu_init)?;
        let scope_start = self.locals.len();
        self.locals
            .push((comprehension.accu_var.clone(), accumulator));
        let accumulator_end = self.locals.len();
        self.locals.push((comprehension.iter_var.clone(), first));
        if let Some(name) = &comprehension.iter_var2 {
            self.locals.push((name.clone(), second));
        }
        let body = self
            .check(&comprehension.loop_cond)
            .and_then(|_| self.check(&comprehension.loop_step));
        self.locals.truncate(accumulator_end);
        let result = body.and_then(|_| self.check(&comprehension.result));
        self.locals.truncate(scope_start);
        result
    }

    fn check_all(&mut self, expressions: &[IdedExpr]) -> Result<Vec<Shape>, CompileError> {
        expressions
            .iter()
            .map(|expression| self.check(expression))
            .collect()
    }
}

fn field_of(
    operand: &Shape,
    field: &str,
    operand_expression: &IdedExpr,
) -> Result<Shape, CompileError> {
    let unknown = || CompileError::UnknownField {
        path: path_of(operand_expression),
        field: field.to_owned(),
    };
    match operand {
        Shape::Dyn => Ok(Shape::Dyn),
        Shape::Map(key, value) if matches!(**key, Shape::String | Shape::Dyn) => {
            Ok((**value).clone())
        }
        Shape::Object(object) => object.field(field).ok_or_else(unknown),
        Shape::Message(message) => message
            .get_field_by_name(field)
            .map(|field| Shape::of_field(&field))
            .ok_or_else(unknown),
        Shape::Map(..)
        | Shape::Bool
        | Shape::Int
        | Shape::Uint
        | Shape::Double
        | Shape::String
        | Shape::Bytes
        | Shape::Null
        | Shape::Timestamp
        | Shape::Duration
        | Shape::Type
        | Shape::List(_) => Err(CompileError::InvalidSelection {
            path: path_of(operand_expression),
            field: field.to_owned(),
            operand: operand.name(),
        }),
    }
}

/// How an operand is named in error messages: `request.items[].sku`.
fn path_of(expression: &IdedExpr) -> String {
    match &expression.expr {
        Expr::Ident(name) => name.clone(),
        Expr::Select(select) => format!("{}.{}", path_of(&select.operand), select.field),
        Expr::Call(call) if call.func_name == operators::INDEX => match call.args.first() {
            Some(operand) => format!("{}[]", path_of(operand)),
            None => "(expression)".to_owned(),
        },
        Expr::Unspecified
        | Expr::Call(_)
        | Expr::Comprehension(_)
        | Expr::List(_)
        | Expr::Literal(_)
        | Expr::Map(_)
        | Expr::Struct(_) => "(expression)".to_owned(),
    }
}

fn literal_shape(literal: &LiteralValue) -> Shape {
    match literal {
        LiteralValue::Boolean(_) => Shape::Bool,
        LiteralValue::Bytes(_) => Shape::Bytes,
        LiteralValue::Double(_) => Shape::Double,
        LiteralValue::Int(_) => Shape::Int,
        LiteralValue::Null => Shape::Null,
        LiteralValue::String(_) => Shape::String,
        LiteralValue::UInt(_) => Shape::Uint,
    }
}

fn optional_syntax() -> CompileError {
    CompileError::Syntax {
        message: "optional values are not supported".to_owned(),
    }
}

#[cfg(test)]
#[path = "checker_test.rs"]
mod checker_test;
