use std::sync::Arc;

use cel::Env;
use cel::common::types::{BOOL_TYPE, INT_TYPE, STRING_TYPE, Type};

use super::error::CompileError;
use super::shape::Shape;

/// The functions of the `strings` extension that expressions may call; the extension's others are not part of
/// Ostrel's CEL dialect.
const STRINGS_EXTENSION_FUNCTIONS: [&str; 6] = [
    "split",
    "lowerAscii",
    "upperAscii",
    "replace",
    "trim",
    "join",
];

/// The functions expressions may call: the CEL standard library without the `optional` library, and the listed
/// `strings` extension functions.
pub(crate) struct FunctionCatalogue {
    standard_library: Env,
    runtime: Arc<Env>,
}

/// How a function is called: `f(x)` or `x.f()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallStyle {
    Global,
    Receiver,
}

impl FunctionCatalogue {
    pub(crate) fn new(runtime: Arc<Env>) -> Self {
        Self {
            standard_library: Env::default().with_optional_support(false).with_stdlib(),
            runtime,
        }
    }

    /// Checks that `name` exists with an overload for `arguments` arguments called in `style`, and returns the
    /// shape of its result.
    pub(crate) fn resolve(
        &self,
        name: &str,
        style: CallStyle,
        arguments: usize,
    ) -> Result<Shape, CompileError> {
        let unknown = || CompileError::UnknownFunction {
            name: name.to_owned(),
        };
        let allowed = self.standard_library.function(name).is_some()
            || STRINGS_EXTENSION_FUNCTIONS.contains(&name);
        if !allowed {
            return Err(unknown());
        }
        let declaration = self.runtime.function(name).ok_or_else(unknown)?;
        let receiver = style == CallStyle::Receiver;
        let parameters = arguments + usize::from(receiver);
        let results: Vec<Shape> = declaration
            .overloads()
            .filter(|overload| {
                overload.is_member_function() == receiver
                    && overload.arg_types().len() == parameters
            })
            .map(|overload| shape_of(overload.result_type()))
            .collect();
        if results.is_empty() {
            return Err(CompileError::NoOverloadForArity {
                function: name.to_owned(),
                arguments,
                receiver,
            });
        }
        Ok(Shape::common(results))
    }
}

fn shape_of(declared: &Type) -> Shape {
    if *declared == BOOL_TYPE {
        Shape::Bool
    } else if *declared == STRING_TYPE {
        Shape::String
    } else if *declared == INT_TYPE {
        Shape::Int
    } else {
        Shape::Dyn
    }
}

#[cfg(test)]
#[path = "functions_test.rs"]
mod functions_test;
