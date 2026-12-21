//! Requests built from inline `.proto` sources, as `protoc` hands them to a plugin.

use ostrel_gateway_proto::ostrel::FILE_DESCRIPTOR_SET;
use prost::Message as _;
use prost_reflect::{DynamicMessage, ReflectMessage as _, Value};
use protox::Compiler;
use protox::file::{
    ChainFileResolver, DescriptorSetFileResolver, File, FileResolver, GoogleFileResolver,
};

use crate::contract::Contract;
use crate::generated::GeneratedFile;
use crate::parameters::RustStubParameters;
use crate::request::Request;

pub(crate) const ORDERS_FILE: &str = "acme/orders/v1/orders.proto";
pub(crate) const PARAMETER: &str = "lang=rust,rust_messages_path=crate::pb";

pub(crate) const ORDERS_HEADER: &str = r#"
syntax = "proto3";
package acme.orders.v1;
import "ostrel/options.proto";
"#;

struct InlineFiles(Vec<(String, String)>);

impl FileResolver for InlineFiles {
    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        self.0
            .iter()
            .find(|(file_name, _)| file_name == name)
            .map_or_else(
                || Err(protox::Error::file_not_found(name)),
                |(_, source)| File::from_source(name, source),
            )
    }
}

/// The encoded `FileDescriptorSet` of `files` (name, source) with every import, as `protoc` compiles
/// them: the bytes keep the Ostrel options, which `prost`'s own descriptor types drop.
pub(crate) fn descriptor_set_of(files: &[(&str, &str)]) -> Vec<u8> {
    let mut resolver = ChainFileResolver::new();
    resolver.add(InlineFiles(
        files
            .iter()
            .map(|(name, source)| ((*name).to_owned(), (*source).to_owned()))
            .collect(),
    ));
    resolver.add(
        DescriptorSetFileResolver::decode(FILE_DESCRIPTOR_SET)
            .expect("Ostrel's descriptor set decodes"),
    );
    resolver.add(GoogleFileResolver::new());
    let mut compiler = Compiler::with_file_resolver(resolver);
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_files(files.iter().map(|(name, _)| *name))
        .expect("test sources compile");
    compiler.encode_file_descriptor_set()
}

pub(crate) fn request_of(files: &[(&str, &str)], parameter: &str) -> Request {
    Request::of(
        files.iter().map(|(name, _)| (*name).to_owned()).collect(),
        parameter.to_owned(),
        &descriptor_set_of(files),
    )
}

/// The descriptor set of one file of package `acme.orders.v1` with `body` after the header.
pub(crate) fn orders_descriptor_set(body: &str) -> Vec<u8> {
    descriptor_set_of(&[(ORDERS_FILE, &format!("{ORDERS_HEADER}{body}"))])
}

/// The request for one file of package `acme.orders.v1` with `body` after the header.
pub(crate) fn orders_request(body: &str) -> Request {
    Request::of(
        vec![ORDERS_FILE.to_owned()],
        PARAMETER.to_owned(),
        &orders_descriptor_set(body),
    )
}

/// The bytes of the `CodeGeneratorRequest` `protoc` would send for one file of `acme.orders.v1`.
pub(crate) fn encoded_request(body: &str) -> Vec<u8> {
    encoded_request_of(&[ORDERS_FILE], PARAMETER, &orders_descriptor_set(body))
}

/// The bytes of a `CodeGeneratorRequest` of its own making.
pub(crate) fn encoded_request_of(
    file_to_generate: &[&str],
    parameter: &str,
    descriptor_set: &[u8],
) -> Vec<u8> {
    let mut request =
        DynamicMessage::new(prost_types::compiler::CodeGeneratorRequest::default().descriptor());
    request.set_field_by_name(
        "file_to_generate",
        Value::List(
            file_to_generate
                .iter()
                .map(|file| Value::String((*file).to_owned()))
                .collect(),
        ),
    );
    request.set_field_by_name("parameter", Value::String(parameter.to_owned()));
    request.set_field_by_name("proto_file", Value::List(files_of(descriptor_set)));
    request.encode_to_vec()
}

/// The same descriptor set with its files in the opposite order, which no answer may depend on.
pub(crate) fn reversed(descriptor_set: &[u8]) -> Vec<u8> {
    let mut files = files_of(descriptor_set);
    files.reverse();
    let mut set = DynamicMessage::new(prost_types::FileDescriptorSet::default().descriptor());
    set.set_field_by_name("file", Value::List(files));
    set.encode_to_vec()
}

fn files_of(descriptor_set: &[u8]) -> Vec<Value> {
    DynamicMessage::decode(
        prost_types::FileDescriptorSet::default().descriptor(),
        descriptor_set,
    )
    .expect("the descriptor set decodes")
    .get_field_by_name("file")
    .and_then(|files| files.as_list().map(<[Value]>::to_vec))
    .expect("a descriptor set carries a list of files")
}

/// The contract of one file of package `acme.orders.v1` with `body` after the header.
pub(crate) fn orders_contract(body: &str) -> Contract {
    Contract::of_request(&orders_request(body)).expect("the test contract reads")
}

/// The stub of one file of package `acme.orders.v1`, as `rust_messages_path=crate::pb` writes it.
pub(crate) fn orders_stub(body: &str) -> String {
    stub_of(&generated_files(body)).to_owned()
}

/// Every file generated for one file of package `acme.orders.v1`.
pub(crate) fn generated_files(body: &str) -> Vec<GeneratedFile> {
    crate::rust::generate(&orders_contract(body), &rust_parameters())
        .expect("the test contract generates")
}

pub(crate) fn rust_parameters() -> RustStubParameters {
    PARAMETER.parse().expect("the test parameters parse")
}

/// The stub of a generated contract, which is its first file.
pub(crate) fn stub_of(files: &[GeneratedFile]) -> &str {
    files
        .first()
        .map(GeneratedFile::content)
        .expect("a contract generates a stub")
}

/// The same request with its files in the opposite order, which no answer may depend on.
pub(crate) fn reversed_request_of(files: &[(&str, &str)], parameter: &str) -> Request {
    Request::of(
        files.iter().map(|(name, _)| (*name).to_owned()).collect(),
        parameter.to_owned(),
        &reversed(&descriptor_set_of(files)),
    )
}

/// The file of a clashing pair, beside the file of `acme.orders.v1` that carries the op.
const CLASHING_FILE: &str = "acme/orders/v1/legacy.proto";

/// A request for a contract of `acme.orders.v1` with one op, beside a file of `syntax` whose message `Clash`
/// has the fields `first` and `second`. The descriptor set is built rather than compiled, because the
/// compiler of these tests refuses the pair itself where `protoc` hands it to a plugin.
pub(crate) fn request_with_a_clashing_pair(syntax: &str, first: &str, second: &str) -> Request {
    request_beside(clashing_message(first, second), syntax)
}

/// The same, with the clashing pair in a message nested in another.
pub(crate) fn request_with_a_clashing_pair_nested(
    syntax: &str,
    first: &str,
    second: &str,
) -> Request {
    request_beside(
        prost_types::DescriptorProto {
            name: Some("Outer".to_owned()),
            nested_type: vec![clashing_message(first, second)],
            ..prost_types::DescriptorProto::default()
        },
        syntax,
    )
}

/// The same, with each field of the pair in a message of its own.
pub(crate) fn request_with_a_pair_split_over_two_messages(
    syntax: &str,
    first: &str,
    second: &str,
) -> Request {
    request_beside(
        prost_types::DescriptorProto {
            name: Some("Outer".to_owned()),
            field: vec![string_field(first, 1)],
            nested_type: vec![prost_types::DescriptorProto {
                name: Some("Inner".to_owned()),
                field: vec![string_field(second, 1)],
                ..prost_types::DescriptorProto::default()
            }],
            ..prost_types::DescriptorProto::default()
        },
        syntax,
    )
}

fn clashing_message(first: &str, second: &str) -> prost_types::DescriptorProto {
    prost_types::DescriptorProto {
        name: Some("Clash".to_owned()),
        field: vec![string_field(first, 1), string_field(second, 2)],
        ..prost_types::DescriptorProto::default()
    }
}

/// An optional string field, which is `optional` in proto2 and singular in proto3: label 1 in both.
fn string_field(name: &str, number: i32) -> prost_types::FieldDescriptorProto {
    prost_types::FieldDescriptorProto {
        name: Some(name.to_owned()),
        number: Some(number),
        label: Some(prost_types::field_descriptor_proto::Label::Optional as i32),
        r#type: Some(prost_types::field_descriptor_proto::Type::String as i32),
        json_name: Some(name.to_owned()),
        ..prost_types::FieldDescriptorProto::default()
    }
}

fn request_beside(message: prost_types::DescriptorProto, syntax: &str) -> Request {
    let beside = prost_types::FileDescriptorProto {
        name: Some(CLASHING_FILE.to_owned()),
        package: Some("acme.orders.v1".to_owned()),
        syntax: Some(syntax.to_owned()),
        message_type: vec![message],
        ..prost_types::FileDescriptorProto::default()
    };
    let mut set = DynamicMessage::decode(
        prost_types::FileDescriptorSet::default().descriptor(),
        orders_descriptor_set(ONE_OP_SOURCE).as_slice(),
    )
    .expect("the descriptor set decodes");
    let mut files = set
        .get_field_by_name("file")
        .and_then(|files| files.as_list().map(<[Value]>::to_vec))
        .expect("a descriptor set carries a list of files");
    files.push(Value::Message(
        DynamicMessage::decode(
            prost_types::FileDescriptorProto::default().descriptor(),
            beside.encode_to_vec().as_slice(),
        )
        .expect("the file decodes"),
    ));
    set.set_field_by_name("file", Value::List(files));
    Request::of(
        vec![ORDERS_FILE.to_owned(), CLASHING_FILE.to_owned()],
        PARAMETER.to_owned(),
        &set.encode_to_vec(),
    )
}

/// One op, which every contract of these requests needs to be a contract at all.
const ONE_OP_SOURCE: &str = "
message M {}
service Orders {
  rpc Create(M) returns (M);
}
";
