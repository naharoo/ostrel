//! Where protobuf-java puts the classes of a contract's messages, which a stub names and cannot ask.
//!
//! The rules are `protoc`'s own: the package is the file's `java_package` option or else its protobuf
//! package; the messages are nested in the file's outer class unless `java_multiple_files` makes them
//! top-level classes; the outer class is the camel-cased file name, which gets `OuterClass` appended when
//! a message or enum of the file has that name, nested ones included, or a service does, unless the file
//! names the outer class itself.

use heck::{ToLowerCamelCase as _, ToShoutySnakeCase as _, ToUpperCamelCase as _};

use crate::contract::{Contract, FieldPlace, MessageType, SourceFile};

/// The simple name of the outer class `protoc` writes for `source`.
pub(super) fn outer_class_name(source: &SourceFile) -> String {
    if let Some(named) = source.java_outer_classname() {
        return named.to_owned();
    }
    let file = source.name().rsplit('/').next().unwrap_or(source.name());
    let stem = file.strip_suffix(".proto").unwrap_or(file);
    let camel = underscores_to_camel(stem);
    if source.names_the_outer_class_cannot_take().contains(&camel) {
        format!("{camel}OuterClass")
    } else {
        camel
    }
}

/// `protoc`'s conversion of a file or field name to a class or accessor name: every character that is no letter or digit is
/// dropped and the letter after it, and the one after a digit, is capitalised.
fn underscores_to_camel(name: &str) -> String {
    let mut camel = String::new();
    let mut capitalise = true;
    for character in name.chars() {
        if character.is_ascii_lowercase() {
            camel.push(if capitalise {
                character.to_ascii_uppercase()
            } else {
                character
            });
            capitalise = false;
        } else if character.is_ascii_uppercase() {
            camel.push(character);
            capitalise = false;
        } else if character.is_ascii_digit() {
            camel.push(character);
            capitalise = true;
        } else {
            capitalise = true;
        }
    }
    camel
}

/// The Java package `protoc` puts the classes of `source` in.
pub(super) fn message_package<'a>(contract: &'a Contract, source: &'a SourceFile) -> &'a str {
    source
        .java_package()
        .unwrap_or_else(|| contract.package().as_str())
}

/// The fully qualified name of the class of `message`.
pub(super) fn message_class(contract: &Contract, message: &MessageType) -> String {
    let source = message.source();
    let mut path = message_package(contract, source).to_owned();
    if !source.java_multiple_files() {
        path.push('.');
        path.push_str(&outer_class_name(source));
    }
    for part in message.nesting() {
        path.push('.');
        path.push_str(part);
    }
    path
}

/// The package and simple name of every top-level class `protoc` writes for the files of the contract:
/// each outer class, and with `java_multiple_files` each message and enum.
pub(super) fn top_level_classes(contract: &Contract) -> Vec<(String, String)> {
    let mut classes = Vec::new();
    for source in contract.sources() {
        let package = message_package(contract, source).to_owned();
        classes.push((package.clone(), outer_class_name(source)));
        if source.java_multiple_files() {
            classes.extend(
                source
                    .top_level_types()
                    .iter()
                    .map(|name| (package.clone(), name.clone())),
            );
        }
    }
    classes
}

/// The name of a type the stub generates for a service or an op.
pub(super) fn type_name(proto_name: &str) -> String {
    proto_name.to_upper_camel_case()
}

/// The upper-camel-case names protoc-java ends an accessor with an underscore for, because the accessor
/// would collide with a method of `Object` or of the generated message base classes. `protoc` compares the
/// camel-cased name, not the proto one, so `class_`, `Class` and `serializedSize` are caught too.
const CAMEL_NAMES_WITH_SUFFIXED_ACCESSORS: [&str; 9] = [
    "Class",
    "CachedSize",
    "SerializedSize",
    "UnknownFields",
    "AllFields",
    "DescriptorForType",
    "DefaultInstanceForType",
    "ParserForType",
    "InitializationErrorString",
];

/// The name protoc-java gives a field in its accessors: `get<Name>` and `has<Name>`. A singular field whose
/// camel-cased name is a repeated sibling's with `List` or `Count` after it gets its field number after the name
/// (`getFooCount2`), as the sibling does (`getFoo1Count`); a name that would collide with a method of the
/// generated classes gets an underscore.
pub(super) fn accessor_name(proto_name: &str, place: &FieldPlace) -> String {
    let mut name = underscores_to_camel(proto_name);
    let clashes_with_a_sibling = place.repeated_siblings().iter().any(|sibling| {
        let camel = underscores_to_camel(sibling);
        name == format!("{camel}List") || name == format!("{camel}Count")
    });
    if clashes_with_a_sibling {
        name.push_str(&place.number().to_string());
    } else if CAMEL_NAMES_WITH_SUFFIXED_ACCESSORS.contains(&name.as_str()) {
        name.push('_');
    }
    name
}

/// The name of a method of a stub.
pub(super) fn method_name(proto_name: &str) -> String {
    proto_name.to_lower_camel_case()
}

/// The name of the constant that holds an op's id.
pub(super) fn constant_name(proto_name: &str) -> String {
    proto_name.to_shouty_snake_case()
}

/// The name of the class that holds a contract's descriptor set: its package, one word per segment.
pub(super) fn descriptor_class_name(contract: &Contract) -> String {
    format!(
        "{}Descriptor",
        contract.package().as_str().to_upper_camel_case()
    )
}

#[cfg(test)]
#[path = "names_test.rs"]
mod names_test;
