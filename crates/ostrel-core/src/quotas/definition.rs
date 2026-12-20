//! Which quotas apply to a call of an op: the cluster's whose globs match it, then the op's own.

use std::collections::BTreeSet;

use ostrel_backend::types::{QuotaTermsError, RateTerms};
use ostrel_config::{CelExpression, QuotaConfig, QuotaKind, QuotaMode};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::{Quota, quota};
use ostrel_registry::op_policy::EffectiveOpPolicy;

/// What a quota limits, with the numbers its kind needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QuotaTerms {
    Rate { rate_per_second: f64, burst: u32 },
    Concurrency { max_in_flight: u32 },
}

/// Who enforces a quota: the Backend exactly, or each node for its share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enforcement {
    Exact,
    Local,
}

/// Where a quota is written, which decides what its key expression may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaSource {
    Cluster,
    Op,
}

/// A quota that applies to calls of an op, before its key is computed for a call.
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaDefinition {
    pub name: String,
    pub key: CelExpression,
    pub terms: QuotaTerms,
    pub enforcement: Enforcement,
    pub source: QuotaSource,
}

/// Why a quota cannot be enforced as written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QuotaDefinitionError {
    #[error("quota `{quota}` is a rate quota and its rate_per_second is not a number above zero")]
    RateNotPositive { quota: String },
    #[error("quota `{quota}` is a rate quota and its burst is below one")]
    BurstNotPositive { quota: String },
    #[error("quota `{quota}` is a rate quota above one call per microsecond")]
    RateTooFine { quota: String },
    #[error("quota `{quota}` is a rate quota whose burst spans more than a year at its rate")]
    RateOutOfRange { quota: String },
    #[error("quota `{quota}` is a concurrency quota and allows no call in flight")]
    LimitNotPositive { quota: String },
    #[error("quota `{quota}` is neither a rate nor a concurrency quota")]
    KindNotKnown { quota: String },
    #[error("quota `{quota}` has a mode that is neither exact nor local")]
    ModeNotKnown { quota: String },
    #[error("quota `{quota}` is named twice for one call")]
    NamedTwice { quota: String },
}

/// The quotas a call of `op` is held to: the cluster's whose globs match `op`, in the order of the config, then
/// the op's own, in the order of its contract. Quotas of other ops are not looked at, so terms that no call of
/// this op reads are not refused here.
pub fn applicable_quotas(
    op: &OpId,
    policy: &EffectiveOpPolicy,
    cluster: &[QuotaConfig],
) -> Result<Vec<QuotaDefinition>, QuotaDefinitionError> {
    let op = op.to_string();
    let mut definitions = Vec::new();
    for quota in cluster
        .iter()
        .filter(|quota| quota.ops.iter().any(|glob| glob.matches(&op)))
    {
        definitions.push(cluster_definition(quota)?);
    }
    for quota in &policy.quotas.value {
        definitions.push(of_op(quota)?);
    }
    let mut named = BTreeSet::new();
    for definition in &definitions {
        if !named.insert(definition.name.as_str()) {
            return Err(QuotaDefinitionError::NamedTwice {
                quota: definition.name.clone(),
            });
        }
    }
    Ok(definitions)
}

/// The definition a cluster quota of the config states, or why no limiter can hold it.
pub fn cluster_definition(quota: &QuotaConfig) -> Result<QuotaDefinition, QuotaDefinitionError> {
    let name = &quota.name;
    let terms = match quota.kind {
        QuotaKind::Rate => rate_terms(name, quota.rate_per_second, quota.burst)?,
        QuotaKind::Concurrency => concurrency_terms(name, quota.max_in_flight)?,
    };
    Ok(QuotaDefinition {
        name: name.clone(),
        key: quota.key.clone(),
        terms,
        enforcement: match quota.mode {
            QuotaMode::Exact => Enforcement::Exact,
            QuotaMode::Local => Enforcement::Local,
        },
        source: QuotaSource::Cluster,
    })
}

fn of_op(definition: &Quota) -> Result<QuotaDefinition, QuotaDefinitionError> {
    let name = &definition.name;
    let terms = match quota::Kind::try_from(definition.kind) {
        Ok(quota::Kind::Rate) => rate_terms(name, definition.rate_per_second, definition.burst)?,
        Ok(quota::Kind::Concurrency) => concurrency_terms(name, definition.max_in_flight)?,
        Ok(quota::Kind::Unspecified) | Err(_) => {
            return Err(QuotaDefinitionError::KindNotKnown {
                quota: name.clone(),
            });
        }
    };
    let enforcement = match quota::Mode::try_from(definition.mode) {
        Ok(quota::Mode::Unspecified | quota::Mode::Exact) => Enforcement::Exact,
        Ok(quota::Mode::Local) => Enforcement::Local,
        Err(_) => {
            return Err(QuotaDefinitionError::ModeNotKnown {
                quota: name.clone(),
            });
        }
    };
    Ok(QuotaDefinition {
        name: name.clone(),
        key: CelExpression::new(&definition.key),
        terms,
        enforcement,
        source: QuotaSource::Op,
    })
}

fn rate_terms(
    name: &str,
    rate_per_second: Option<f64>,
    burst: Option<u32>,
) -> Result<QuotaTerms, QuotaDefinitionError> {
    let rate_per_second = rate_per_second
        .filter(|rate| rate.is_finite() && *rate > 0.0)
        .ok_or_else(|| QuotaDefinitionError::RateNotPositive {
            quota: name.to_owned(),
        })?;
    let burst =
        burst
            .filter(|burst| *burst > 0)
            .ok_or_else(|| QuotaDefinitionError::BurstNotPositive {
                quota: name.to_owned(),
            })?;
    RateTerms::new(rate_per_second, burst).map_err(|error| {
        let quota = name.to_owned();
        match error {
            QuotaTermsError::RateNotPositive => QuotaDefinitionError::RateNotPositive { quota },
            QuotaTermsError::RateTooFine => QuotaDefinitionError::RateTooFine { quota },
            QuotaTermsError::RateOutOfRange => QuotaDefinitionError::RateOutOfRange { quota },
            QuotaTermsError::ZeroBurst => QuotaDefinitionError::BurstNotPositive { quota },
            QuotaTermsError::ZeroSlots => QuotaDefinitionError::LimitNotPositive { quota },
        }
    })?;
    Ok(QuotaTerms::Rate {
        rate_per_second,
        burst,
    })
}

fn concurrency_terms(
    name: &str,
    max_in_flight: Option<u32>,
) -> Result<QuotaTerms, QuotaDefinitionError> {
    let max_in_flight = max_in_flight.filter(|limit| *limit > 0).ok_or_else(|| {
        QuotaDefinitionError::LimitNotPositive {
            quota: name.to_owned(),
        }
    })?;
    Ok(QuotaTerms::Concurrency { max_in_flight })
}

#[cfg(test)]
#[path = "definition_test.rs"]
mod definition_test;
