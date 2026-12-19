//! The names of a Python stub: where it is written, how it reaches the `_pb2` modules of the official
//! generator and how it reads their fields.

use heck::{ToShoutySnakeCase as _, ToSnakeCase as _, ToUpperCamelCase as _};

use crate::keywords::is_python_keyword;

fn stem_of(proto_file: &str) -> &str {
    let name = proto_file.rsplit('/').next().unwrap_or(proto_file);
    name.strip_suffix(".proto").unwrap_or(name)
}

/// The dotted module the official generator writes for a proto file, under the package the stub imports
/// the messages from.
pub(super) fn message_module(package: &str, proto_file: &str) -> String {
    format!("{package}.{}_pb2", stem_of(proto_file))
}

/// The package and the module name of `message_module`, as `from <package> import <module>` takes them.
pub(super) fn message_import(package: &str, proto_file: &str) -> (String, String) {
    let module = message_module(package, proto_file);
    module
        .rsplit_once('.')
        .map_or((String::new(), module.clone()), |(parent, name)| {
            (parent.to_owned(), name.to_owned())
        })
}

/// Where the stub is written: in the directory of the message package, named for the first proto file.
pub(super) fn stub_path(package: &str, proto_file: &str) -> String {
    format!(
        "{}/{}_ostrel.py",
        package.replace('.', "/"),
        stem_of(proto_file)
    )
}

/// The name the official generator gives a nested message, reached through the messages around it.
pub(super) fn message_type(nesting: &[String]) -> String {
    nesting.join(".")
}

/// The expression that reads the field `proto_name` of `holder`; a field named like a keyword cannot be
/// written with a dot.
pub(super) fn field_access(holder: &str, proto_name: &str) -> String {
    if is_python_keyword(proto_name) {
        format!("getattr({holder}, \"{proto_name}\")")
    } else {
        format!("{holder}.{proto_name}")
    }
}

/// The name of a class a stub generates for a service, an op or an error.
pub(super) fn type_name(proto_name: &str) -> String {
    proto_name.to_upper_camel_case()
}

/// The name of a method, a function or a module-private value of a stub.
pub(super) fn method_name(proto_name: &str) -> String {
    proto_name.to_snake_case()
}

/// The name of the constant that holds an op's id.
pub(super) fn constant_name(proto_name: &str) -> String {
    proto_name.to_shouty_snake_case()
}

#[cfg(test)]
#[path = "names_test.rs"]
mod names_test;
