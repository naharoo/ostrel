//! The ops of a contract as the registry reads them: each rpc of the contract package's services, with its
//! effective Op Policy and the payload schemas of its request and response.

use std::collections::BTreeMap;

use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_gateway_proto::ostrel::OpOptions;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use prost_reflect::prost::DecodeError;
use prost_reflect::{DescriptorPool, MessageDescriptor, MethodDescriptor, ServiceDescriptor};

use crate::contract_descriptor::{
    ElementPath, exchange_pattern, read_op_options, read_service_defaults,
    unknown_op_option_fields, unknown_service_default_fields,
};
use crate::op_policy::{ClusterPolicy, EffectiveOpPolicy, InvalidOptions, SourceLayer};
use crate::schema_validation::{PayloadSchema, ValidateRuleError, ValidateRuleErrors};
use crate::semantic_rules::ResolvedOp;

/// An op whose options read into an effective Op Policy and whose payload rules can be enforced.
#[derive(Debug, Clone)]
pub struct ContractOp {
    id: OpId,
    method: MethodDescriptor,
    policy: EffectiveOpPolicy,
    request_schema: PayloadSchema,
    response_schema: PayloadSchema,
}

impl ContractOp {
    pub fn id(&self) -> &OpId {
        &self.id
    }

    pub fn method(&self) -> &MethodDescriptor {
        &self.method
    }

    pub fn policy(&self) -> &EffectiveOpPolicy {
        &self.policy
    }

    pub fn request_schema(&self) -> &PayloadSchema {
        &self.request_schema
    }

    pub fn response_schema(&self) -> &PayloadSchema {
        &self.response_schema
    }

    pub(crate) fn resolved(&self) -> ResolvedOp<'_> {
        ResolvedOp::new(&self.method, &self.policy)
    }
}

/// An op whose options or payload rules cannot be read; never without errors.
#[derive(Debug, Clone)]
pub struct FailedOp {
    pub id: OpId,
    pub method: MethodDescriptor,
    pub errors: Vec<OptionsError>,
}

/// The ops of a contract, in service and declaration order.
#[derive(Debug, Clone)]
pub struct ContractOps {
    pub ops: Vec<ContractOp>,
    pub failed: Vec<FailedOp>,
    /// Every error of every failed op, each once, in the order found.
    pub errors: Vec<OptionsError>,
}

/// Why options, or the payload rules of an op's messages, cannot be read.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum OptionsError {
    #[error("{path}: the Ostrel options do not decode: {source}")]
    Undecodable {
        path: ElementPath,
        #[source]
        source: DecodeError,
    },
    #[error("{path}: the field is unknown to Ostrel's ostrel/options.proto")]
    UnknownField { path: ElementPath },
    #[error("{op}: {source}")]
    Invalid {
        op: OpId,
        #[source]
        source: InvalidOptions,
    },
    #[error("{0}")]
    ValidateRule(ValidateRuleError),
}

/// The `OpId` of an rpc of a contract package's service.
#[expect(
    clippy::expect_used,
    reason = "a valid contract package, a service name and an rpc name, all protobuf identifiers, form an OpId"
)]
pub(crate) fn op_id(method: &MethodDescriptor) -> OpId {
    format!("{}/{}", method.parent_service().full_name(), method.name())
        .parse()
        .expect("the rpcs of a contract package's services have OpIds")
}

/// Reads every op of `package`'s services in `pool`, resolving its Op Policy with `policy`. The services of
/// dependency packages are not ops.
pub fn read_contract_ops(
    pool: &DescriptorPool,
    package: &ContractPackage,
    policy: &ClusterPolicy,
) -> ContractOps {
    let mut reader = OpReader {
        policy,
        schemas: BTreeMap::new(),
        read: ContractOps {
            ops: Vec::new(),
            failed: Vec::new(),
            errors: Vec::new(),
        },
    };
    for service in pool
        .services()
        .filter(|service| service.package_name() == package.as_str())
    {
        reader.read_service(&service);
    }
    reader.read
}

struct OpReader<'a> {
    policy: &'a ClusterPolicy,
    schemas: BTreeMap<String, Result<PayloadSchema, ValidateRuleErrors>>,
    read: ContractOps,
}

impl OpReader<'_> {
    fn read_service(&mut self, service: &ServiceDescriptor) {
        let mut service_errors = Vec::new();
        let defaults = read_service_defaults(service)
            .inspect_err(|source| {
                service_errors.push(OptionsError::Undecodable {
                    path: ElementPath::service(service),
                    source: source.clone(),
                });
            })
            .ok();
        service_errors.extend(
            unknown_service_default_fields(service)
                .unwrap_or_default()
                .iter()
                .map(|field| OptionsError::UnknownField {
                    path: ElementPath::service_option(service, field),
                }),
        );
        for method in service.methods() {
            let id = op_id(&method);
            self.read_op(id, method, defaults.as_ref(), service_errors.clone());
        }
    }

    fn read_op(
        &mut self,
        id: OpId,
        method: MethodDescriptor,
        defaults: Option<&OpOptions>,
        mut errors: Vec<OptionsError>,
    ) {
        let options = read_op_options(&method)
            .inspect_err(|source| {
                errors.push(OptionsError::Undecodable {
                    path: ElementPath::op(&id),
                    source: source.clone(),
                });
            })
            .ok();
        errors.extend(
            unknown_op_option_fields(&method)
                .unwrap_or_default()
                .iter()
                .map(|field| OptionsError::UnknownField {
                    path: ElementPath::option(&method, field, SourceLayer::Op),
                }),
        );
        let policy = match (defaults, &options) {
            (Some(defaults), Some(options)) => self
                .policy
                .resolve(&id, Some(defaults), Some(options))
                .map(|policy| {
                    if exchange_pattern(&method) == ExchangePattern::RequestResponse {
                        policy
                    } else {
                        policy.for_a_stream()
                    }
                })
                .inspect_err(|source| {
                    errors.push(OptionsError::Invalid {
                        op: id.clone(),
                        source: source.clone(),
                    });
                })
                .ok(),
            _ => None,
        };
        let request_schema = self.schema(method.input(), &mut errors);
        let response_schema = self.schema(method.output(), &mut errors);
        self.record(&errors);
        match (policy, request_schema, response_schema) {
            (Some(policy), Some(request_schema), Some(response_schema)) if errors.is_empty() => {
                self.read.ops.push(ContractOp {
                    id,
                    method,
                    policy,
                    request_schema,
                    response_schema,
                });
            }
            _ => self.read.failed.push(FailedOp { id, method, errors }),
        }
    }

    /// The schema of `message`, built once per message type.
    fn schema(
        &mut self,
        message: MessageDescriptor,
        errors: &mut Vec<OptionsError>,
    ) -> Option<PayloadSchema> {
        let built = self
            .schemas
            .entry(message.full_name().to_owned())
            .or_insert_with(|| PayloadSchema::new(message));
        match built {
            Ok(schema) => Some(schema.clone()),
            Err(rule_errors) => {
                errors.extend(
                    rule_errors
                        .as_slice()
                        .iter()
                        .cloned()
                        .map(OptionsError::ValidateRule),
                );
                None
            }
        }
    }

    fn record(&mut self, errors: &[OptionsError]) {
        for error in errors {
            if !self.read.errors.contains(error) {
                self.read.errors.push(error.clone());
            }
        }
    }
}

#[cfg(test)]
#[path = "contract_ops_test.rs"]
mod contract_ops_test;
