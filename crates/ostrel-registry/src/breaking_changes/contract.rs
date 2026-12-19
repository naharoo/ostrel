use std::collections::BTreeMap;

use ostrel_gateway_proto::identifiers::{ContractPackage, OpId, OpIdError};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{self as proto, Dispatch};
use prost_reflect::prost::DecodeError;
use prost_reflect::{DescriptorPool, MethodDescriptor};

use crate::contract_descriptor::{
    ElementPath, exchange_pattern, read_op_options, read_service_defaults,
};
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
            let service_defaults = read_service_defaults(&service).map_err(|source| {
                ReadContractError::UndecodableOptions {
                    path: ElementPath::service(&service),
                    source,
                }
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
    let op_options =
        read_op_options(method).map_err(|source| ReadContractError::UndecodableOptions {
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

#[cfg(test)]
#[path = "contract_test.rs"]
mod contract_test;
