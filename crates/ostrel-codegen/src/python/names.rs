//! The names of a Python stub: where it is written, how it reaches the `_pb2` modules of the official
//! generator and how it reads their fields.

use heck::{ToShoutySnakeCase as _, ToSnakeCase as _, ToUpperCamelCase as _};

use crate::keywords::is_python_keyword;

/// The path of a proto file without its suffix, as the official generator makes a module name of it: a
/// dash in a name becomes an underscore.
fn module_path_of(proto_file: &str) -> String {
    proto_file
        .strip_suffix(".proto")
        .unwrap_or(proto_file)
        .replace('-', "_")
}

/// The dotted module the official generator writes for a proto file: its path with `_pb2`, under `prefix`
/// where the modules are imported from a package of their own.
pub(super) fn message_module(prefix: &str, proto_file: &str) -> String {
    let module = format!("{}_pb2", module_path_of(proto_file)).replace('/', ".");
    if prefix.is_empty() {
        module
    } else {
        format!("{prefix}.{module}")
    }
}

/// The package and the module name of `message_module`, as `from <package> import <module>` takes them; the
/// package is empty for a module at the top level.
pub(super) fn message_import(prefix: &str, proto_file: &str) -> (String, String) {
    let module = message_module(prefix, proto_file);
    module
        .rsplit_once('.')
        .map_or((String::new(), module.clone()), |(parent, name)| {
            (parent.to_owned(), name.to_owned())
        })
}

/// Where the stub is written: beside the module of the first proto file, named for it.
pub(super) fn stub_path(prefix: &str, proto_file: &str) -> String {
    let path = format!("{}_ostrel.py", module_path_of(proto_file));
    if prefix.is_empty() {
        path
    } else {
        format!("{}/{path}", prefix.replace('.', "/"))
    }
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
