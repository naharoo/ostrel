//! Requests built from inline `.proto` sources, as `protoc` hands them to a plugin.

use ostrel_proto::ostrel::FILE_DESCRIPTOR_SET;
use prost::Message as _;
use prost_reflect::{DynamicMessage, ReflectMessage as _, Value};
use protox::Compiler;
use protox::file::{
    ChainFileResolver, DescriptorSetFileResolver, File, FileResolver, GoogleFileResolver,
};

use crate::contract::Contract;
use crate::parameters::RustStubParameters;
use crate::request::Request;
use crate::rust::GeneratedFile;

pub(crate) const ORDERS_FILE: &str = "acme/orders/v1/orders.proto";
pub(crate) const PARAMETER: &str = "lang=rust,rust_messages_path=crate::pb";

const ORDERS_HEADER: &str = r#"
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

fn orders_files(body: &str) -> Vec<(&str, String)> {
    vec![(ORDERS_FILE, format!("{ORDERS_HEADER}{body}"))]
}

/// The descriptor set of one file of package `acme.orders.v1` with `body` after the header.
pub(crate) fn orders_descriptor_set(body: &str) -> Vec<u8> {
    let files = orders_files(body);
    descriptor_set_of(&[(ORDERS_FILE, files[0].1.as_str())])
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
    let descriptor_set = DynamicMessage::decode(
        prost_types::FileDescriptorSet::default().descriptor(),
        orders_descriptor_set(body).as_slice(),
    )
    .expect("the descriptor set decodes");
    let mut request =
        DynamicMessage::new(prost_types::compiler::CodeGeneratorRequest::default().descriptor());
    request.set_field_by_name(
        "file_to_generate",
        Value::List(vec![Value::String(ORDERS_FILE.to_owned())]),
    );
    request.set_field_by_name("parameter", Value::String(PARAMETER.to_owned()));
    request.set_field_by_name(
        "proto_file",
        descriptor_set
            .get_field_by_name("file")
            .map(std::borrow::Cow::into_owned)
            .expect("the descriptor set carries files"),
    );
    request.encode_to_vec()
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
