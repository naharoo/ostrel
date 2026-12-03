use std::collections::HashMap;

use proptest::prelude::*;
use prost::Message;
use prost_reflect::{DescriptorPool, Value};
use prost_types::field_descriptor_proto::Type;
use prost_types::source_code_info::Location;
use prost_types::{
    DescriptorProto, EnumDescriptorProto, EnumValueDescriptorProto, FieldDescriptorProto,
    FileDescriptorProto, FileDescriptorSet, SourceCodeInfo,
};
use protox::file::{ChainFileResolver, File, FileResolver, GoogleFileResolver};

use super::*;

const OPTIONS_PROTO_SOURCE: &str = include_str!("../../../../proto/ostrel/options.proto");

struct InlineSources(HashMap<String, String>);

impl FileResolver for InlineSources {
    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        match self.0.get(name) {
            Some(source) => File::from_source(name, source),
            None => Err(protox::Error::file_not_found(name)),
        }
    }
}

/// Compiles inline sources the way `ostrel contract push` does: with imports and source info.
fn compile(sources: &[(&str, &str)], files_to_compile: &[&str]) -> Vec<u8> {
    let inline = InlineSources(
        sources
            .iter()
            .map(|&(name, source)| (name.to_owned(), source.to_owned()))
            .collect(),
    );
    let mut resolver = ChainFileResolver::new();
    resolver.add(inline);
    resolver.add(GoogleFileResolver::new());
    let mut compiler = protox::Compiler::with_file_resolver(resolver);
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_files(files_to_compile)
        .unwrap();
    compiler.encode_file_descriptor_set()
}

fn encode(files: Vec<FileDescriptorProto>) -> Vec<u8> {
    FileDescriptorSet { file: files }.encode_to_vec()
}

fn decode(canonical: &CanonicalDescriptorSet) -> FileDescriptorSet {
    FileDescriptorSet::decode(canonical.as_bytes()).unwrap()
}

fn named_file(name: &str) -> FileDescriptorProto {
    FileDescriptorProto {
        name: Some(name.to_owned()),
        ..FileDescriptorProto::default()
    }
}

fn field(name: &str, number: i32) -> FieldDescriptorProto {
    FieldDescriptorProto {
        name: Some(name.to_owned()),
        number: Some(number),
        r#type: Some(Type::String.into()),
        ..FieldDescriptorProto::default()
    }
}

fn message(name: &str, fields: Vec<FieldDescriptorProto>) -> DescriptorProto {
    DescriptorProto {
        name: Some(name.to_owned()),
        field: fields,
        ..DescriptorProto::default()
    }
}

fn file_with_messages(name: &str, messages: Vec<DescriptorProto>) -> FileDescriptorProto {
    FileDescriptorProto {
        message_type: messages,
        ..named_file(name)
    }
}

fn source_code_info() -> SourceCodeInfo {
    SourceCodeInfo {
        location: vec![Location {
            path: vec![4, 0],
            span: vec![1, 0, 12],
            leading_comments: Some(" A comment.\n".to_owned()),
            ..Location::default()
        }],
    }
}

fn file_names(set: &FileDescriptorSet) -> Vec<&str> {
    set.file.iter().map(FileDescriptorProto::name).collect()
}

fn first_field_json_name(set: &FileDescriptorSet) -> &str {
    set.file[0].message_type[0].field[0].json_name()
}

const ORDERS_PROTO: &str = r#"
syntax = "proto3";
package acme.orders.v1;

import "acme/common/v1/money.proto";

// Creates orders.
message CreateOrder {
  string order_id = 1;
  acme.common.v1.Money total = 2;
  Line first_line = 3;

  message Line {
    string sku_code = 1;
  }
}
"#;

const MONEY_PROTO: &str = r#"
syntax = "proto3";
package acme.common.v1;

message Money {
  string currency_code = 1;
  int64 minor_units = 2;
}
"#;

fn orders_descriptor_set() -> Vec<u8> {
    compile(
        &[
            ("acme/orders/v1/orders.proto", ORDERS_PROTO),
            ("acme/common/v1/money.proto", MONEY_PROTO),
        ],
        &["acme/orders/v1/orders.proto"],
    )
}

#[test]
fn canonicalize_removes_source_code_info_from_every_file() {
    let compiled = orders_descriptor_set();
    assert!(
        FileDescriptorSet::decode(compiled.as_slice())
            .unwrap()
            .file
            .iter()
            .all(|file| file.source_code_info.is_some()),
        "the compiled set carries source info"
    );

    let canonical = canonicalize(&compiled).unwrap();

    assert!(
        decode(&canonical)
            .file
            .iter()
            .all(|file| file.source_code_info.is_none())
    );
}

#[test]
fn canonicalize_computes_json_name_of_a_field_that_has_none() {
    let set = encode(vec![file_with_messages(
        "a.proto",
        vec![message("Order", vec![field("order_id", 1)])],
    )]);

    let canonical = canonicalize(&set).unwrap();

    assert_eq!(first_field_json_name(&decode(&canonical)), "orderId");
}

#[test]
fn canonicalize_computes_json_name_of_fields_in_nested_messages() {
    let mut outer = message("Order", vec![]);
    outer.nested_type = vec![message("Line", vec![field("sku_code", 1)])];
    let set = encode(vec![file_with_messages("a.proto", vec![outer])]);

    let canonical = canonicalize(&set).unwrap();

    assert_eq!(
        decode(&canonical).file[0].message_type[0].nested_type[0].field[0].json_name(),
        "skuCode"
    );
}

#[test]
fn canonicalize_computes_json_name_of_file_level_extensions() {
    let file = FileDescriptorProto {
        extension: vec![FieldDescriptorProto {
            extendee: Some(".google.protobuf.MethodOptions".to_owned()),
            ..field("audit_label", 50_000)
        }],
        ..named_file("a.proto")
    };

    let canonical = canonicalize(&encode(vec![file])).unwrap();

    assert_eq!(
        decode(&canonical).file[0].extension[0].json_name(),
        "auditLabel"
    );
}

#[test]
fn canonicalize_computes_json_name_of_message_level_extensions() {
    let mut holder = message("Holder", vec![]);
    holder.extension = vec![FieldDescriptorProto {
        extendee: Some(".google.protobuf.MethodOptions".to_owned()),
        ..field("audit_label", 50_000)
    }];
    let set = encode(vec![file_with_messages("a.proto", vec![holder])]);

    let canonical = canonicalize(&set).unwrap();

    assert_eq!(
        decode(&canonical).file[0].message_type[0].extension[0].json_name(),
        "auditLabel"
    );
}

#[test]
fn canonicalize_keeps_an_explicit_json_name() {
    let explicit = FieldDescriptorProto {
        json_name: Some("@id".to_owned()),
        ..field("order_id", 1)
    };
    let set = encode(vec![file_with_messages(
        "a.proto",
        vec![message("Order", vec![explicit])],
    )]);

    let canonical = canonicalize(&set).unwrap();

    assert_eq!(first_field_json_name(&decode(&canonical)), "@id");
}

#[test]
fn canonicalize_keeps_an_explicit_empty_json_name() {
    let explicit = FieldDescriptorProto {
        json_name: Some(String::new()),
        ..field("order_id", 1)
    };
    let set = encode(vec![file_with_messages(
        "a.proto",
        vec![message("Order", vec![explicit])],
    )]);

    let canonical = canonicalize(&set).unwrap();

    let decoded = decode(&canonical);
    let json_name = &decoded.file[0].message_type[0].field[0].json_name;
    assert_eq!(json_name.as_deref(), Some(""));
}

#[test]
fn canonicalize_gives_a_set_without_json_names_the_compilers_json_names() {
    let compiled = orders_descriptor_set();
    let mut stripped = FileDescriptorSet::decode(compiled.as_slice()).unwrap();
    let orders_file = stripped
        .file
        .iter()
        .find(|file| file.name() == "acme/orders/v1/orders.proto")
        .unwrap();
    assert_eq!(
        orders_file.message_type[0].field[0].json_name.as_deref(),
        Some("orderId"),
        "the compiler populates json_name"
    );
    for file in &mut stripped.file {
        for message in &mut file.message_type {
            strip_json_names(message);
        }
    }

    let from_compiler = canonicalize(&compiled).unwrap();
    let from_stripped = canonicalize(&stripped.encode_to_vec()).unwrap();

    assert_eq!(from_stripped, from_compiler);
}

fn strip_json_names(message: &mut DescriptorProto) {
    for field in &mut message.field {
        field.json_name = None;
    }
    for nested in &mut message.nested_type {
        strip_json_names(nested);
    }
}

#[test]
fn canonicalize_sorts_files_by_name_in_byte_order() {
    let set = encode(vec![
        named_file("b/z.proto"),
        named_file("a.proto"),
        named_file("B.proto"),
        named_file("b.proto"),
    ]);

    let canonical = canonicalize(&set).unwrap();

    assert_eq!(
        file_names(&decode(&canonical)),
        ["B.proto", "a.proto", "b.proto", "b/z.proto"]
    );
}

#[test]
fn canonicalize_keeps_messages_fields_and_enum_values_in_declaration_order() {
    let file = FileDescriptorProto {
        message_type: vec![
            message("Zeta", vec![field("second", 2), field("first", 1)]),
            message("Alpha", vec![]),
        ],
        enum_type: vec![EnumDescriptorProto {
            name: Some("Status".to_owned()),
            value: vec![
                EnumValueDescriptorProto {
                    name: Some("STATUS_DONE".to_owned()),
                    number: Some(2),
                    ..EnumValueDescriptorProto::default()
                },
                EnumValueDescriptorProto {
                    name: Some("STATUS_UNSPECIFIED".to_owned()),
                    number: Some(0),
                    ..EnumValueDescriptorProto::default()
                },
            ],
            ..EnumDescriptorProto::default()
        }],
        ..named_file("a.proto")
    };

    let canonical = canonicalize(&encode(vec![file])).unwrap();

    let decoded = decode(&canonical);
    let file = &decoded.file[0];
    let message_names: Vec<_> = file
        .message_type
        .iter()
        .map(DescriptorProto::name)
        .collect();
    let field_names: Vec<_> = file.message_type[0]
        .field
        .iter()
        .map(FieldDescriptorProto::name)
        .collect();
    let value_names: Vec<_> = file.enum_type[0]
        .value
        .iter()
        .map(EnumValueDescriptorProto::name)
        .collect();
    assert_eq!(message_names, ["Zeta", "Alpha"]);
    assert_eq!(field_names, ["second", "first"]);
    assert_eq!(value_names, ["STATUS_DONE", "STATUS_UNSPECIFIED"]);
}

#[test]
fn canonicalize_gives_reordered_fields_a_different_content_hash() {
    let declared = encode(vec![file_with_messages(
        "a.proto",
        vec![message(
            "Order",
            vec![field("first", 1), field("second", 2)],
        )],
    )]);
    let reordered = encode(vec![file_with_messages(
        "a.proto",
        vec![message(
            "Order",
            vec![field("second", 2), field("first", 1)],
        )],
    )]);

    assert_ne!(
        canonicalize(&declared).unwrap().content_hash(),
        canonicalize(&reordered).unwrap().content_hash()
    );
}

const ORDERS_WITH_OPTIONS_PROTO: &str = r#"
syntax = "proto3";
package acme.orders.v1;

import "ostrel/options.proto";

message CreateOrderRequest { string order_id = 1; }
message CreateOrderResponse {}

service Orders {
  rpc CreateOrder(CreateOrderRequest) returns (CreateOrderResponse) {
    option (ostrel.op) = { timeout: "TIMEOUT" };
  }
}
"#;

fn orders_with_timeout(timeout: &str) -> Vec<u8> {
    let orders = ORDERS_WITH_OPTIONS_PROTO.replace("TIMEOUT", timeout);
    compile(
        &[
            ("acme/orders/v1/orders.proto", &orders),
            ("ostrel/options.proto", OPTIONS_PROTO_SOURCE),
        ],
        &["acme/orders/v1/orders.proto"],
    )
}

#[test]
fn canonicalize_keeps_custom_options() {
    let canonical = canonicalize(&orders_with_timeout("5s")).unwrap();

    let pool = DescriptorPool::decode(canonical.as_bytes()).unwrap();
    let op_option = pool.get_extension_by_name("ostrel.op").unwrap();
    let method_options = pool
        .get_service_by_name("acme.orders.v1.Orders")
        .unwrap()
        .methods()
        .next()
        .unwrap()
        .options();
    let Value::Message(op_options) = method_options.get_extension(&op_option).into_owned() else {
        panic!("(ostrel.op) is a message");
    };
    assert_eq!(
        op_options
            .get_field_by_name("timeout")
            .unwrap()
            .into_owned(),
        Value::String("5s".to_owned())
    );
}

#[test]
fn canonicalize_gives_a_changed_custom_option_a_different_content_hash() {
    let five_seconds = canonicalize(&orders_with_timeout("5s")).unwrap();
    let six_seconds = canonicalize(&orders_with_timeout("6s")).unwrap();

    assert_ne!(five_seconds.content_hash(), six_seconds.content_hash());
}

fn encoded_file_with_unknown_field() -> Vec<u8> {
    let mut file = named_file("a.proto").encode_to_vec();
    prost::encoding::uint64::encode(999, &7, &mut file);
    file
}

fn encoded_set_of(encoded_files: &[Vec<u8>]) -> Vec<u8> {
    let mut set = Vec::new();
    for file in encoded_files {
        prost::encoding::bytes::encode(1, file, &mut set);
    }
    set
}

#[test]
fn canonicalize_keeps_unknown_fields() {
    let set = encoded_set_of(&[encoded_file_with_unknown_field()]);

    let canonical = canonicalize(&set).unwrap();

    assert_eq!(canonical.as_bytes(), set.as_slice());
}

#[test]
fn canonicalize_gives_an_unknown_field_a_different_content_hash() {
    let with_unknown = encoded_set_of(&[encoded_file_with_unknown_field()]);
    let without_unknown = encode(vec![named_file("a.proto")]);

    assert_ne!(
        canonicalize(&with_unknown).unwrap().content_hash(),
        canonicalize(&without_unknown).unwrap().content_hash()
    );
}

#[test]
fn canonicalize_encodes_fields_in_field_number_order() {
    let mut out_of_order = Vec::new();
    prost::encoding::string::encode(2, &"acme.v1".to_owned(), &mut out_of_order);
    prost::encoding::string::encode(1, &"a.proto".to_owned(), &mut out_of_order);
    let in_order = FileDescriptorProto {
        package: Some("acme.v1".to_owned()),
        ..named_file("a.proto")
    };

    let canonical = canonicalize(&encoded_set_of(&[out_of_order])).unwrap();

    assert_eq!(canonical.as_bytes(), encode(vec![in_order]).as_slice());
}

#[test]
fn canonicalize_encodes_repeated_scalars_the_same_whether_packed_or_not() {
    let unpacked = FileDescriptorProto {
        dependency: vec!["b.proto".to_owned()],
        public_dependency: vec![0],
        ..named_file("a.proto")
    };
    let mut packed = Vec::new();
    prost::encoding::string::encode(1, &"a.proto".to_owned(), &mut packed);
    prost::encoding::string::encode(3, &"b.proto".to_owned(), &mut packed);
    prost::encoding::int32::encode_packed(10, &[0], &mut packed);

    let from_packed = canonicalize(&encoded_set_of(&[packed])).unwrap();
    let from_unpacked = canonicalize(&encode(vec![unpacked])).unwrap();

    assert_eq!(from_packed, from_unpacked);
}

#[test]
fn canonicalize_produces_identical_bytes_for_identical_input() {
    let compiled = orders_descriptor_set();

    let first = canonicalize(&compiled).unwrap();
    let second = canonicalize(&compiled).unwrap();

    assert_eq!(first.as_bytes(), second.as_bytes());
}

#[test]
fn canonicalize_is_idempotent() {
    let canonical = canonicalize(&orders_with_timeout("5s")).unwrap();

    let canonicalized_again = canonicalize(canonical.as_bytes()).unwrap();

    assert_eq!(canonicalized_again, canonical);
}

#[test]
fn canonicalize_produces_the_pinned_encoding_and_content_hash() {
    let set = encode(vec![FileDescriptorProto {
        source_code_info: Some(source_code_info()),
        ..named_file("a.proto")
    }]);

    let canonical = canonicalize(&set).unwrap();

    assert_eq!(canonical.as_bytes(), b"\x0a\x09\x0a\x07a.proto");
    assert_eq!(
        canonical.content_hash().as_str(),
        "sha256:af5226c22ecde06aebd3ef6eeaf65d82d808e7174c73c22788650bbe1f5248af"
    );
}

#[test]
fn into_bytes_yields_the_canonical_encoding() {
    let set = encode(vec![named_file("a.proto")]);

    let canonical = canonicalize(&set).unwrap();

    assert_eq!(canonical.into_bytes(), b"\x0a\x09\x0a\x07a.proto");
}

#[test]
fn content_hash_is_the_hash_of_the_canonical_bytes() {
    let canonical = canonicalize(&orders_descriptor_set()).unwrap();

    assert_eq!(
        canonical.content_hash(),
        &ContentHash::of_canonical_bytes(canonical.as_bytes())
    );
}

/// The message of the `prost::DecodeError` a `Decode` error wraps; `None` for any other outcome. `DecodeError` has
/// no supported public constructor, so tests compare its message rather than the error itself.
fn decode_error_message(
    result: &Result<CanonicalDescriptorSet, CanonicalizeError>,
) -> Option<String> {
    match result {
        Err(CanonicalizeError::Decode(error)) => Some(error.to_string()),
        _ => None,
    }
}

#[test]
fn canonicalize_rejects_bytes_that_are_not_a_descriptor_set() {
    let result = canonicalize(&[0xff, 0xff]);

    assert_eq!(
        decode_error_message(&result).as_deref(),
        Some("failed to decode Protobuf message: invalid varint")
    );
}

#[test]
fn canonicalize_rejects_a_file_name_that_is_not_utf8() {
    let mut file = Vec::new();
    prost::encoding::bytes::encode(1, &vec![0xc3, 0x28], &mut file);

    let result = canonicalize(&encoded_set_of(&[file]));

    assert_eq!(
        decode_error_message(&result).as_deref(),
        Some("failed to decode Protobuf message: invalid string value: data is not UTF-8 encoded")
    );
}

#[test]
fn canonicalize_rejects_an_empty_descriptor_set() {
    assert_eq!(canonicalize(&[]), Err(CanonicalizeError::NoFiles));
}

#[test]
fn canonicalize_rejects_a_file_without_a_name() {
    let set = encode(vec![named_file("a.proto"), FileDescriptorProto::default()]);

    assert_eq!(
        canonicalize(&set),
        Err(CanonicalizeError::UnnamedFile { index: 1 })
    );
}

#[test]
fn canonicalize_rejects_a_file_with_an_empty_name() {
    let set = encode(vec![named_file("")]);

    assert_eq!(
        canonicalize(&set),
        Err(CanonicalizeError::UnnamedFile { index: 0 })
    );
}

#[test]
fn canonicalize_rejects_two_files_with_the_same_name() {
    let set = encode(vec![
        named_file("a.proto"),
        named_file("b.proto"),
        named_file("a.proto"),
    ]);

    assert_eq!(
        canonicalize(&set),
        Err(CanonicalizeError::DuplicateFile {
            name: "a.proto".to_owned()
        })
    );
}

#[test]
fn canonicalize_rejects_a_field_without_name_or_json_name() {
    let unnamed = FieldDescriptorProto {
        number: Some(1),
        ..FieldDescriptorProto::default()
    };
    let set = encode(vec![file_with_messages(
        "a.proto",
        vec![message("Order", vec![unnamed])],
    )]);

    assert_eq!(
        canonicalize(&set),
        Err(CanonicalizeError::UnnamedField {
            file: "a.proto".to_owned()
        })
    );
}

#[test]
fn canonicalize_accepts_a_field_without_name_that_has_a_json_name() {
    let unnamed = FieldDescriptorProto {
        number: Some(1),
        json_name: Some("orderId".to_owned()),
        ..FieldDescriptorProto::default()
    };
    let set = encode(vec![file_with_messages(
        "a.proto",
        vec![message("Order", vec![unnamed])],
    )]);

    assert_eq!(
        first_field_json_name(&decode(&canonicalize(&set).unwrap())),
        "orderId"
    );
}

fn identifier() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9]{0,3}(_[a-z0-9]{1,3}){0,2}"
}

fn arbitrary_field() -> impl Strategy<Value = FieldDescriptorProto> {
    (
        identifier(),
        1..10_000_i32,
        prop::option::of("[a-zA-Z]{1,4}"),
    )
        .prop_map(|(name, number, json_name)| FieldDescriptorProto {
            json_name,
            ..field(&name, number)
        })
}

fn arbitrary_message() -> impl Strategy<Value = DescriptorProto> {
    (
        "[A-Z][a-zA-Z0-9]{0,5}",
        prop::collection::vec(arbitrary_field(), 1..4),
    )
        .prop_map(|(name, fields)| message(&name, fields))
}

fn arbitrary_files() -> impl Strategy<Value = Vec<FileDescriptorProto>> {
    prop::collection::vec(
        (
            "[a-z]{1,4}(/[a-z]{1,4})?",
            "[a-z]{1,4}(\\.[a-z]{1,4})?",
            prop::collection::vec(arbitrary_message(), 1..3),
        ),
        1..5,
    )
    .prop_map(|files| {
        files
            .into_iter()
            .enumerate()
            .map(|(index, (stem, package, messages))| FileDescriptorProto {
                package: Some(package),
                ..file_with_messages(&format!("{stem}_{index}.proto"), messages)
            })
            .collect()
    })
}

fn arbitrary_source_code_info() -> impl Strategy<Value = Option<SourceCodeInfo>> {
    prop::option::of(
        prop::collection::vec(
            (
                prop::collection::vec(0..10_i32, 0..4),
                prop::collection::vec(0..100_i32, 3..=4),
                prop::option::of("[ -~]{0,20}"),
            ),
            0..4,
        )
        .prop_map(|locations| SourceCodeInfo {
            location: locations
                .into_iter()
                .map(|(path, span, leading_comments)| Location {
                    path,
                    span,
                    leading_comments,
                    ..Location::default()
                })
                .collect(),
        }),
    )
}

/// A set of files and the same files shuffled, each copy with its own arbitrary source info.
fn files_and_reordered_copy_with_other_source_info()
-> impl Strategy<Value = (Vec<FileDescriptorProto>, Vec<FileDescriptorProto>)> {
    arbitrary_files().prop_flat_map(|files| {
        let count = files.len();
        (
            prop::collection::vec(arbitrary_source_code_info(), count),
            Just(files.clone()),
            prop::collection::vec(arbitrary_source_code_info(), count),
            Just(files).prop_shuffle(),
        )
            .prop_map(|(original_infos, original, copy_infos, copy)| {
                (
                    with_source_code_info(original, original_infos),
                    with_source_code_info(copy, copy_infos),
                )
            })
    })
}

fn with_source_code_info(
    files: Vec<FileDescriptorProto>,
    infos: Vec<Option<SourceCodeInfo>>,
) -> Vec<FileDescriptorProto> {
    files
        .into_iter()
        .zip(infos)
        .map(|(file, source_code_info)| FileDescriptorProto {
            source_code_info,
            ..file
        })
        .collect()
}

#[derive(Debug, Clone)]
enum SemanticChange {
    RenameField,
    RenumberField,
    ChangeFieldType,
    SetDifferentJsonName,
    RenameMessage,
    ChangePackage,
    AddField,
    RemoveField,
    AddMessage,
    RemoveFile,
    RenameFile,
}

fn semantic_change() -> impl Strategy<Value = SemanticChange> {
    prop_oneof![
        Just(SemanticChange::RenameField),
        Just(SemanticChange::RenumberField),
        Just(SemanticChange::ChangeFieldType),
        Just(SemanticChange::SetDifferentJsonName),
        Just(SemanticChange::RenameMessage),
        Just(SemanticChange::ChangePackage),
        Just(SemanticChange::AddField),
        Just(SemanticChange::RemoveField),
        Just(SemanticChange::AddMessage),
        Just(SemanticChange::RemoveFile),
        Just(SemanticChange::RenameFile),
    ]
}

#[derive(Debug, Clone)]
struct ChangeTarget {
    file: prop::sample::Index,
    message: prop::sample::Index,
    field: prop::sample::Index,
}

fn apply(change: &SemanticChange, files: &mut Vec<FileDescriptorProto>, target: &ChangeTarget) {
    let file_index = target.file.index(files.len());
    let target_file = &mut files[file_index];
    let message_index = target.message.index(target_file.message_type.len());
    let target_message = &mut target_file.message_type[message_index];
    let field_index = target.field.index(target_message.field.len());
    let target_field = &mut target_message.field[field_index];
    match change {
        SemanticChange::RenameField => {
            target_field.name = Some(format!("{}x", target_field.name()));
        }
        SemanticChange::RenumberField => {
            target_field.number = Some(target_field.number() + 10_000);
        }
        SemanticChange::ChangeFieldType => target_field.r#type = Some(Type::Int64.into()),
        SemanticChange::SetDifferentJsonName => {
            target_field.json_name = Some(format!("{}X", target_field.json_name()));
        }
        SemanticChange::RenameMessage => {
            target_message.name = Some(format!("{}X", target_message.name()));
        }
        SemanticChange::ChangePackage => {
            target_file.package = Some(format!("{}.x", target_file.package()));
        }
        SemanticChange::AddField => target_message.field.push(field("added", 20_000)),
        SemanticChange::RemoveField => {
            target_message.field.remove(field_index);
        }
        SemanticChange::AddMessage => target_file.message_type.push(message("Added", vec![])),
        SemanticChange::RenameFile => {
            target_file.name = Some(format!("x{}", target_file.name()));
        }
        SemanticChange::RemoveFile => {
            files.remove(file_index);
        }
    }
}

proptest! {
    #[test]
    fn content_hash_ignores_file_order_and_source_code_info(
        (original, reordered) in files_and_reordered_copy_with_other_source_info()
    ) {
        let original_hash = canonicalize(&encode(original)).unwrap().content_hash().clone();
        let reordered_hash = canonicalize(&encode(reordered)).unwrap().content_hash().clone();

        prop_assert_eq!(original_hash, reordered_hash);
    }

    #[test]
    fn content_hash_changes_with_every_semantic_change(
        original in arbitrary_files(),
        change in semantic_change(),
        (file, message, field) in any::<(prop::sample::Index, prop::sample::Index, prop::sample::Index)>(),
    ) {
        let mut changed = original.clone();
        apply(&change, &mut changed, &ChangeTarget { file, message, field });
        prop_assume!(!changed.is_empty());

        let original_hash = canonicalize(&encode(original)).unwrap().content_hash().clone();
        let changed_hash = canonicalize(&encode(changed)).unwrap().content_hash().clone();

        prop_assert_ne!(original_hash, changed_hash);
    }
}
