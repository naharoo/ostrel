//! Requests built from inline `.proto` sources, as `protoc` hands them to a plugin.

use ostrel_proto::ostrel::FILE_DESCRIPTOR_SET;
use prost_types::compiler::CodeGeneratorRequest;
use protox::Compiler;
use protox::file::{
    ChainFileResolver, DescriptorSetFileResolver, File, FileResolver, GoogleFileResolver,
};

use crate::contract::Contract;
use crate::parameters::RustStubParameters;
use crate::rust::GeneratedFile;

pub(crate) const ORDERS_FILE: &str = "acme/orders/v1/orders.proto";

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

/// The request `protoc` sends for `files` (name, source), with every import in `proto_file` as `protoc`
/// includes it.
pub(crate) fn request_of(files: &[(&str, &str)], parameter: &str) -> CodeGeneratorRequest {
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
    CodeGeneratorRequest {
        file_to_generate: files.iter().map(|(name, _)| (*name).to_owned()).collect(),
        parameter: Some(parameter.to_owned()),
        proto_file: compiler.file_descriptor_set().file,
        compiler_version: None,
    }
}

/// The request for one file of package `acme.orders.v1` with `body` after the header.
pub(crate) fn orders_request(body: &str) -> CodeGeneratorRequest {
    request_of(
        &[(ORDERS_FILE, &format!("{ORDERS_HEADER}{body}"))],
        "lang=rust,rust_messages_path=crate::pb",
    )
}

/// The contract of one file of package `acme.orders.v1` with `body` after the header.
pub(crate) fn orders_contract(body: &str) -> Contract {
    Contract::of_request(&orders_request(body)).expect("the test contract reads")
}

/// The stub of one file of package `acme.orders.v1`, as `rust_messages_path=crate::pb` writes it.
pub(crate) fn orders_stub(body: &str) -> String {
    stub_of(&orders_files(body)).to_owned()
}

/// Every file generated for one file of package `acme.orders.v1`.
pub(crate) fn orders_files(body: &str) -> Vec<GeneratedFile> {
    crate::rust::generate(&orders_contract(body), &rust_parameters())
        .expect("the test contract generates")
}

pub(crate) fn rust_parameters() -> RustStubParameters {
    "lang=rust,rust_messages_path=crate::pb"
        .parse()
        .expect("the test parameters parse")
}

/// The stub of a generated contract, which is its first file.
pub(crate) fn stub_of(files: &[GeneratedFile]) -> &str {
    files
        .first()
        .map(GeneratedFile::content)
        .expect("a contract generates a stub")
}
