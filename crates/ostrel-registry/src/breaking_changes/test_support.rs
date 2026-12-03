//! Contracts compiled from inline `.proto` sources, shared by the breaking-change unit tests.

use std::collections::BTreeSet;

use ostrel_config::{AuthzDefaults, CapsConfig, OpPolicyDefaults};
use ostrel_proto::identifiers::{ContractPackage, OpId};
use ostrel_proto::ostrel::FILE_DESCRIPTOR_SET;
use prost_reflect::DescriptorPool;
use protox::Compiler;
use protox::file::{
    ChainFileResolver, DescriptorSetFileResolver, File, FileResolver, GoogleFileResolver,
};

use super::{BreakingChange, ContractDescriptors, ElementPath, check_breaking_changes};
use crate::op_policy::ClusterPolicy;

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

pub(crate) fn path(text: &str) -> ElementPath {
    ElementPath::literal(text)
}

pub(crate) fn cluster_policy() -> ClusterPolicy {
    cluster_policy_with(&OpPolicyDefaults::default())
}

pub(crate) fn cluster_policy_with(defaults: &OpPolicyDefaults) -> ClusterPolicy {
    ClusterPolicy::new(
        defaults,
        &AuthzDefaults::default(),
        &[],
        &CapsConfig::default(),
    )
    .expect("test cluster policy is valid")
}

/// The `acme.orders.v1` contract of `body`, read with the default cluster policy.
pub(crate) fn contract(body: &str) -> ContractDescriptors {
    ContractDescriptors::read(orders_pool(body), &package(), &cluster_policy())
        .expect("test contract reads")
}

/// The breaking changes from `old` to `new`, with no op in use; empty when the change is compatible.
pub(crate) fn changes(old: &str, new: &str) -> Vec<BreakingChange> {
    match check_breaking_changes(&contract(old), &contract(new), &BTreeSet::new()) {
        Ok(_) => Vec::new(),
        Err(breaking) => breaking.as_slice().to_vec(),
    }
}
