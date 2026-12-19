//! Contracts compiled from inline `.proto` sources, shared by the registry's unit tests.

use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_gateway_proto::ostrel::FILE_DESCRIPTOR_SET;
use prost_reflect::DescriptorPool;
use protox::Compiler;
use protox::file::{
    ChainFileResolver, DescriptorSetFileResolver, File, FileResolver, GoogleFileResolver,
};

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

/// A pool compiled from `files` (name, source), with `ostrel/options.proto` and the well-known types
/// available as imports.
pub(crate) fn pool_of(files: &[(&str, &str)]) -> DescriptorPool {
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
        .open_files(files.iter().map(|(name, _)| *name))
        .expect("test sources compile");
    compiler.descriptor_pool()
}

/// The `acme.orders.v1` source of `body`, which may use `(ostrel.op)` options.
pub(crate) fn orders_source(body: &str) -> String {
    format!("{ORDERS_HEADER}{body}")
}

/// A pool of one file of package `acme.orders.v1` with `body` as its contents after the header.
pub(crate) fn orders_pool(body: &str) -> DescriptorPool {
    pool_of(&[(ORDERS_FILE, &orders_source(body))])
}

pub(crate) fn package() -> ContractPackage {
    "acme.orders.v1".parse().expect("test package is valid")
}

pub(crate) fn op(text: &str) -> OpId {
    text.parse().expect("test OpId is valid")
}
