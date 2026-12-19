use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use prost_reflect::MethodDescriptor;

use super::{SemanticRule, SemanticViolation};
use crate::contract_descriptor::{ElementPath, exchange_pattern};
use crate::op_policy::{EffectiveOpPolicy, SourceLayer};

/// An op of the contract being checked, with its effective Op Policy.
#[derive(Debug, Clone)]
pub struct ResolvedOp<'a> {
    method: &'a MethodDescriptor,
    policy: &'a EffectiveOpPolicy,
    exchange_pattern: ExchangePattern,
}

impl<'a> ResolvedOp<'a> {
    pub fn new(method: &'a MethodDescriptor, policy: &'a EffectiveOpPolicy) -> Self {
        Self {
            method,
            policy,
            exchange_pattern: exchange_pattern(method),
        }
    }

    pub fn method(&self) -> &'a MethodDescriptor {
        self.method
    }

    pub fn policy(&self) -> &'a EffectiveOpPolicy {
        self.policy
    }

    /// Any exchange pattern but `REQUEST_RESPONSE`.
    pub fn is_streaming(&self) -> bool {
        self.exchange_pattern != ExchangePattern::RequestResponse
    }

    /// The protobuf name of the exchange pattern, as messages show it.
    pub(super) fn exchange_pattern_name(&self) -> &'static str {
        self.exchange_pattern.as_str_name()
    }

    /// A violation of `rule` at the op itself.
    pub(super) fn violation_of_op(&self, rule: SemanticRule, message: String) -> SemanticViolation {
        SemanticViolation {
            rule,
            path: ElementPath::method(self.method),
            message,
        }
    }

    /// A violation of `rule` at the option `field` of the layer that supplied it.
    pub(super) fn violation(
        &self,
        rule: SemanticRule,
        field: &str,
        source: SourceLayer,
        message: String,
    ) -> SemanticViolation {
        SemanticViolation {
            rule,
            path: ElementPath::option(self.method, field, source),
            message,
        }
    }
}

#[cfg(test)]
#[path = "resolved_op_test.rs"]
mod resolved_op_test;
