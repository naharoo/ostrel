//! The names of a TypeScript stub: where it is written, how it reaches the message modules of
//! `@bufbuild/protobuf` v2 and how it names what they hold.
//!
//! protobuf-es writes `<path of the proto file without .proto>_pb.ts` beside the file's own path, names a
//! message type after the message (a nested one `Outer_Inner`), its schema `<Type>Schema`, and a field in
//! lower camel case.

use heck::{ToLowerCamelCase as _, ToShoutySnakeCase as _, ToUpperCamelCase as _};

/// The module protobuf-es writes for a proto file, without an extension.
pub(super) fn message_module(proto_file: &str) -> String {
    format!(
        "{}_pb",
        proto_file.strip_suffix(".proto").unwrap_or(proto_file)
    )
}

/// Where the stub is written: beside the proto file, named for it.
pub(super) fn stub_path(proto_file: &str) -> String {
    format!(
        "{}_ostrel.ts",
        proto_file.strip_suffix(".proto").unwrap_or(proto_file)
    )
}

/// The directory of a path, empty at the root.
pub(super) fn directory_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

/// The module specifier, without an extension, of the module at `to` as the module in directory `from`
/// imports it.
pub(super) fn relative_import(from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    let to: Vec<&str> = to.split('/').filter(|part| !part.is_empty()).collect();
    let (module, directories) = to
        .split_last()
        .map_or((&"", &[][..]), |(last, rest)| (last, rest));
    let common = from
        .iter()
        .zip(directories)
        .take_while(|(left, right)| left == right)
        .count();
    let mut path = if common == from.len() {
        "./".to_owned()
    } else {
        "../".repeat(from.len() - common)
    };
    for directory in directories.iter().skip(common) {
        path.push_str(directory);
        path.push('/');
    }
    path.push_str(module);
    path
}

/// The name protobuf-es gives the type of a message: its nesting joined by underscores.
pub(super) fn message_type(nesting: &[String]) -> String {
    nesting.join("_")
}

/// The properties of every JavaScript object, which a field named like one gets a `$` after.
const FIELDS_WITH_ESCAPED_PROPERTIES: [&str; 4] = ["constructor", "toString", "toJSON", "valueOf"];

/// protobuf-es's `protoCamelCase`.
fn proto_camel_case(proto_name: &str) -> String {
    let mut property = String::new();
    let mut capitalise_next = false;
    for character in proto_name.chars() {
        if character == '_' {
            capitalise_next = true;
        } else if character.is_ascii_digit() {
            property.push(character);
            capitalise_next = false;
        } else {
            property.push(if capitalise_next {
                character.to_ascii_uppercase()
            } else {
                character
            });
            capitalise_next = false;
        }
    }
    property
}

/// The property protobuf-es gives a field or a `oneof`: `protoCamelCase` of its name, escaped where it is the
/// name of a property every object has.
pub(super) fn field_name(proto_name: &str) -> String {
    let mut property = proto_camel_case(proto_name);
    if FIELDS_WITH_ESCAPED_PROPERTIES.contains(&property.as_str()) {
        property.push('$');
    }
    property
}

/// The `case` protobuf-es gives a member of a `oneof`, which is no property and so is never escaped.
pub(super) fn oneof_case(proto_name: &str) -> String {
    proto_camel_case(proto_name)
}

/// The name of a type or a constant object the stub generates for a service or an op.
pub(super) fn type_name(proto_name: &str) -> String {
    proto_name.to_upper_camel_case()
}

/// The name of a method or a function of a stub.
pub(super) fn method_name(proto_name: &str) -> String {
    proto_name.to_lower_camel_case()
}

/// The name of the constant that holds an op's id.
pub(super) fn constant_name(proto_name: &str) -> String {
    proto_name.to_shouty_snake_case()
}

#[cfg(test)]
#[path = "names_test.rs"]
mod names_test;
