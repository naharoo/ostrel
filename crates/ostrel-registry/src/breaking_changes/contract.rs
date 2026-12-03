use std::collections::BTreeMap;
use std::sync::LazyLock;

use ostrel_proto::identifiers::{ContractPackage, OpId, OpIdError};
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::{self as proto, Dispatch, FILE_DESCRIPTOR_SET};
use prost_reflect::prost::{DecodeError, Message as _};
use prost_reflect::{
    DescriptorPool, DynamicMessage, ExtensionDescriptor, MessageDescriptor, MethodDescriptor,
};

use super::ElementPath;
use crate::op_policy::{ClusterPolicy, InvalidOptions};

/// A contract's descriptor pool with what the breaking-change rules need of each op: its signature, its
/// effective dispatch and its declared errors.
#[derive(Debug, Clone)]
pub struct ContractDescriptors {
    pool: DescriptorPool,
    package: ContractPackage,
    ops: BTreeMap<OpId, ContractOp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ContractOp {
    pub(super) request: String,
    pub(super) response: String,
    pub(super) exchange_pattern: ExchangePattern,
    pub(super) dispatch: Dispatch,
    pub(super) declared_errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ReadContractError {
    #[error("{name} is not an OpId: {source}")]
    InvalidOpId {
        name: String,
        #[source]
        source: OpIdError,
    },
    #[error("the Ostrel options of {path} do not decode: {source}")]
    UndecodableOptions {
        path: ElementPath,
        #[source]
        source: DecodeError,
    },
    #[error("the Op Policy of {op} does not resolve: {source}")]
    InvalidOptions {
        op: OpId,
        #[source]
        source: InvalidOptions,
    },
}

impl ContractDescriptors {
    /// Reads the ops of `package`'s services in `pool`, resolving each op's policy with `policy`.
    ///
    /// Options are read by their field numbers in Ostrel's own `ostrel/options.proto`, whatever the contract's
    /// copy of that file calls them.
    pub fn read(
        pool: DescriptorPool,
        package: &ContractPackage,
        policy: &ClusterPolicy,
    ) -> Result<Self, ReadContractError> {
        let mut ops = BTreeMap::new();
        for service in pool
            .services()
            .filter(|service| service.package_name() == package.as_str())
        {
            let service_defaults = decode_ostrel_options(
                &service.options(),
                &OSTREL_OPTIONS.service_options,
                &OSTREL_OPTIONS.service_defaults,
            )
            .map_err(|source| ReadContractError::UndecodableOptions {
                path: ElementPath::service(&service),
                source,
            })?;
            for method in service.methods() {
                let (op, contract_op) = read_op(&method, &service_defaults, policy)?;
                ops.insert(op, contract_op);
            }
        }
        Ok(Self {
            pool,
            package: package.clone(),
            ops,
        })
    }

    /// The ops in `OpId` order.
    pub fn ops(&self) -> impl Iterator<Item = &OpId> {
        self.ops.keys()
    }

    pub(super) fn op(&self, op: &OpId) -> Option<&ContractOp> {
        self.ops.get(op)
    }

    pub(super) fn op_entries(&self) -> impl Iterator<Item = (&OpId, &ContractOp)> {
        self.ops.iter()
    }

    pub(super) fn pool(&self) -> &DescriptorPool {
        &self.pool
    }

    pub(super) fn package(&self) -> &ContractPackage {
        &self.package
    }
}

fn read_op(
    method: &MethodDescriptor,
    service_defaults: &proto::OpOptions,
    policy: &ClusterPolicy,
) -> Result<(OpId, ContractOp), ReadContractError> {
    let name = format!("{}/{}", method.parent_service().full_name(), method.name());
    let op: OpId = name
        .parse()
        .map_err(|source| ReadContractError::InvalidOpId { name, source })?;
    let op_options = decode_ostrel_options(
        &method.options(),
        &OSTREL_OPTIONS.method_options,
        &OSTREL_OPTIONS.op,
    )
    .map_err(|source| ReadContractError::UndecodableOptions {
        path: ElementPath::op(&op),
        source,
    })?;
    let effective = match policy.resolve(&op, Some(service_defaults), Some(&op_options)) {
        Ok(effective) => effective,
        Err(source) => return Err(ReadContractError::InvalidOptions { op, source }),
    };
    let contract_op = ContractOp {
        request: method.input().full_name().to_owned(),
        response: method.output().full_name().to_owned(),
        exchange_pattern: exchange_pattern(method),
        dispatch: effective.dispatch.value,
        declared_errors: effective.errors.value,
    };
    Ok((op, contract_op))
}

fn exchange_pattern(method: &MethodDescriptor) -> ExchangePattern {
    match (method.is_client_streaming(), method.is_server_streaming()) {
        (false, false) => ExchangePattern::RequestResponse,
        (false, true) => ExchangePattern::RequestStream,
        (true, false) => ExchangePattern::StreamRequest,
        (true, true) => ExchangePattern::Channel,
    }
}

/// The descriptors of `ostrel/options.proto` as Ostrel compiled it.
struct OstrelOptions {
    method_options: MessageDescriptor,
    service_options: MessageDescriptor,
    op: ExtensionDescriptor,
    service_defaults: ExtensionDescriptor,
}

static OSTREL_OPTIONS: LazyLock<OstrelOptions> = LazyLock::new(ostrel_options);

#[expect(
    clippy::expect_used,
    reason = "the descriptor set is generated at build time from ostrel/options.proto and its imports"
)]
fn ostrel_options() -> OstrelOptions {
    let pool = DescriptorPool::decode(FILE_DESCRIPTOR_SET)
        .expect("the descriptor set Ostrel was compiled from decodes");
    let message = |name: &str| {
        pool.get_message_by_name(name)
            .expect("Ostrel's descriptor set includes descriptor.proto")
    };
    let extension = |name: &str| {
        pool.get_extension_by_name(name)
            .expect("Ostrel's descriptor set includes ostrel/options.proto")
    };
    OstrelOptions {
        method_options: message("google.protobuf.MethodOptions"),
        service_options: message("google.protobuf.ServiceOptions"),
        op: extension("ostrel.op"),
        service_defaults: extension("ostrel.service_defaults"),
    }
}

/// The `OpOptions` an options message holds under `extension`'s field number; all fields unset when it holds
/// none.
fn decode_ostrel_options(
    options: &DynamicMessage,
    container: &MessageDescriptor,
    extension: &ExtensionDescriptor,
) -> Result<proto::OpOptions, DecodeError> {
    let reread = DynamicMessage::decode(container.clone(), options.encode_to_vec().as_slice())?;
    reread
        .get_extension(extension)
        .as_message()
        .map(DynamicMessage::transcode_to)
        .transpose()
        .map(Option::unwrap_or_default)
}

#[cfg(test)]
#[path = "contract_test.rs"]
mod contract_test;
