use std::collections::BTreeMap;
use std::slice;

use ostrel_backend::types::{Revision, RevisionMeta, RevisionNumber};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_gateway_proto::op_options::is_deprecated;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use prost_reflect::DescriptorPool;

use crate::ContractRules;
use crate::contract_descriptor::exchange_pattern;
use crate::contract_ops::{ContractOp, FailedOp, OptionsError, op_id, read_contract_ops};
use crate::op_policy::{CapsExceeded, EffectiveOpPolicy};
use crate::schema_validation::PayloadSchema;
use crate::semantic_rules::SemanticRuleErrors;
use crate::servability::UnservableLabel;

/// A revision as a node holds it: its own descriptor pool, so contracts that embed different versions of a
/// shared package never meet, and each op re-validated against the node's current config.
#[derive(Debug)]
pub struct LoadedRevision {
    meta: RevisionMeta,
    pool: DescriptorPool,
    ops: Vec<LoadedOp>,
    by_id: BTreeMap<OpId, usize>,
}

#[derive(Debug, Clone)]
pub struct LoadedOp {
    id: OpId,
    pattern: ExchangePattern,
    deprecated: bool,
    validity: OpValidity,
}

/// Whether calls may use an op under the current config.
#[derive(Debug, Clone)]
pub enum OpValidity {
    Valid(ValidOp),
    /// Calls to the op are rejected with `POLICY_INVALID`.
    Invalid(InvalidOp),
}

#[derive(Debug, Clone)]
pub struct ValidOp {
    policy: EffectiveOpPolicy,
    request_schema: PayloadSchema,
    response_schema: PayloadSchema,
    unservable_labels: Vec<UnservableLabel>,
}

#[derive(Debug, Clone)]
pub struct InvalidOp {
    /// Absent when the op's options no longer read into an Op Policy.
    policy: Option<EffectiveOpPolicy>,
    /// Never empty.
    reasons: Vec<InvalidReason>,
}

/// Why an op of a stored revision is INVALID under the current config.
#[derive(Debug, Clone, PartialEq)]
pub enum InvalidReason {
    /// Never empty.
    Options(Vec<OptionsError>),
    Semantic(SemanticRuleErrors),
    Caps(CapsExceeded),
}

/// A stored revision whose descriptor set does not build a descriptor pool.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("revision {revision} of {package} does not load: {reason}")]
pub struct RevisionLoadError {
    pub package: ContractPackage,
    pub revision: RevisionNumber,
    pub reason: String,
}

impl LoadedRevision {
    /// Builds the revision's descriptor pool and re-validates each op against `rules`: an op whose options no
    /// longer read, or that breaks a semantic rule or a cap, is INVALID; a valid op lists the labels it exposes
    /// that no Listener can serve any more.
    pub fn load(revision: &Revision, rules: &ContractRules) -> Result<Self, RevisionLoadError> {
        let meta = revision.meta.clone();
        let pool = DescriptorPool::decode(revision.descriptor_set.as_ref()).map_err(|error| {
            RevisionLoadError {
                package: meta.package.clone(),
                revision: meta.revision,
                reason: error.to_string(),
            }
        })?;
        let read = read_contract_ops(&pool, &meta.package, rules.policy());
        let mut loaded: BTreeMap<OpId, LoadedOp> = read
            .ops
            .iter()
            .map(|op| (op.id().clone(), revalidated(op, rules)))
            .chain(
                read.failed
                    .into_iter()
                    .map(|failed| (failed.id.clone(), unreadable(failed))),
            )
            .collect();
        let ops: Vec<LoadedOp> = pool
            .services()
            .filter(|service| service.package_name() == meta.package.as_str())
            .flat_map(|service| service.methods().collect::<Vec<_>>())
            .filter_map(|method| loaded.remove(&op_id(&method)))
            .collect();
        let by_id = ops
            .iter()
            .enumerate()
            .map(|(index, op)| (op.id.clone(), index))
            .collect();
        Ok(Self {
            meta,
            pool,
            ops,
            by_id,
        })
    }

    pub fn meta(&self) -> &RevisionMeta {
        &self.meta
    }

    pub fn pool(&self) -> &DescriptorPool {
        &self.pool
    }

    /// In service and declaration order.
    pub fn ops(&self) -> impl Iterator<Item = &LoadedOp> {
        self.ops.iter()
    }

    pub fn op(&self, id: &OpId) -> Option<&LoadedOp> {
        self.by_id.get(id).and_then(|index| self.ops.get(*index))
    }

    pub fn invalid_op_count(&self) -> usize {
        self.ops.iter().filter(|op| !op.validity.is_valid()).count()
    }
}

impl LoadedOp {
    pub fn id(&self) -> &OpId {
        &self.id
    }

    /// The exchange pattern the `stream` keywords of the rpc declare.
    pub fn pattern(&self) -> ExchangePattern {
        self.pattern
    }

    /// Set by the standard `deprecated` option on the rpc or on its service.
    pub fn is_deprecated(&self) -> bool {
        self.deprecated
    }

    pub fn validity(&self) -> &OpValidity {
        &self.validity
    }

    /// The effective Op Policy, also of an INVALID op whose options still read.
    pub fn policy(&self) -> Option<&EffectiveOpPolicy> {
        match &self.validity {
            OpValidity::Valid(valid) => Some(&valid.policy),
            OpValidity::Invalid(invalid) => invalid.policy.as_ref(),
        }
    }
}

impl OpValidity {
    pub fn is_valid(&self) -> bool {
        matches!(self, Self::Valid(_))
    }

    /// Empty for a valid op.
    pub fn invalid_reasons(&self) -> &[InvalidReason] {
        match self {
            Self::Valid(_) => &[],
            Self::Invalid(invalid) => &invalid.reasons,
        }
    }

    /// Why the op is invalid, one text per reason and per option error; empty for a valid op.
    pub fn invalid_reason_texts(&self) -> Vec<String> {
        self.invalid_reasons()
            .iter()
            .flat_map(|reason| match reason {
                InvalidReason::Options(errors) => errors.iter().map(ToString::to_string).collect(),
                InvalidReason::Semantic(errors) => vec![errors.to_string()],
                InvalidReason::Caps(exceeded) => vec![exceeded.to_string()],
            })
            .collect()
    }

    /// Whether calls arriving through a Listener serving `label` may use the op: it is valid, and `label` is not
    /// one it exposes that no Listener can serve any more. Whether the op exposes `label` at all is the
    /// caller's check.
    pub fn is_servable_via(&self, label: &str) -> bool {
        match self {
            Self::Valid(valid) => !valid
                .unservable_labels
                .iter()
                .any(|unservable| unservable.label == label),
            Self::Invalid(_) => false,
        }
    }
}

impl ValidOp {
    pub fn policy(&self) -> &EffectiveOpPolicy {
        &self.policy
    }

    pub fn request_schema(&self) -> &PayloadSchema {
        &self.request_schema
    }

    pub fn response_schema(&self) -> &PayloadSchema {
        &self.response_schema
    }

    /// In `expose` order.
    pub fn unservable_labels(&self) -> &[UnservableLabel] {
        &self.unservable_labels
    }
}

fn revalidated(op: &ContractOp, rules: &ContractRules) -> LoadedOp {
    let mut reasons = Vec::new();
    if let Err(errors) = rules.check_semantics(slice::from_ref(op)) {
        reasons.push(InvalidReason::Semantic(errors));
    }
    if let Err(exceeded) = rules.policy().check_caps(op.policy()) {
        reasons.push(InvalidReason::Caps(exceeded));
    }
    let validity = if reasons.is_empty() {
        OpValidity::Valid(ValidOp {
            policy: op.policy().clone(),
            request_schema: op.request_schema().clone(),
            response_schema: op.response_schema().clone(),
            unservable_labels: rules.unservable_labels(op),
        })
    } else {
        OpValidity::Invalid(InvalidOp {
            policy: Some(op.policy().clone()),
            reasons,
        })
    };
    LoadedOp {
        id: op.id().clone(),
        pattern: exchange_pattern(op.method()),
        deprecated: is_deprecated(op.method()),
        validity,
    }
}

fn unreadable(failed: FailedOp) -> LoadedOp {
    LoadedOp {
        pattern: exchange_pattern(&failed.method),
        deprecated: is_deprecated(&failed.method),
        id: failed.id,
        validity: OpValidity::Invalid(InvalidOp {
            policy: None,
            reasons: vec![InvalidReason::Options(failed.errors)],
        }),
    }
}

#[cfg(test)]
#[path = "loaded_test.rs"]
mod loaded_test;
