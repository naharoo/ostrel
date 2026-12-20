use std::collections::BTreeSet;

use ostrel_backend::types::{QuotaTermsError, RateTerms};
use ostrel_gateway_proto::ostrel::{Quota, quota};

use super::violation::instead;
use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `QUOTA_DEFINITION`: each of the op's quotas has a known kind and mode and the limits its kind requires, limits
/// a limiter can hold, and a name of its own.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let quotas = &op.policy().quotas;
    quotas
        .value
        .iter()
        .flat_map(problems)
        .chain(names_used_twice(&quotas.value))
        .map(|message| {
            op.violation(
                SemanticRule::QuotaDefinition,
                PolicyField::Quotas.path(),
                quotas.source,
                message,
            )
        })
        .collect()
}

/// One message for each name that two or more of the quotas carry.
fn names_used_twice(quotas: &[Quota]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut repeated = BTreeSet::new();
    for definition in quotas {
        if !seen.insert(definition.name.as_str()) {
            repeated.insert(definition.name.as_str());
        }
    }
    repeated
        .into_iter()
        .map(|name| format!("quota `{name}` is named twice in the op"))
        .collect()
}

fn problems(definition: &Quota) -> Vec<String> {
    let name = &definition.name;
    let mut found = Vec::new();
    match quota::Kind::try_from(definition.kind) {
        Ok(quota::Kind::Rate) => {
            let rate = definition.rate_per_second;
            if !rate.is_some_and(|rate| rate.is_finite() && rate > 0.0) {
                found.push(format!(
                    "quota `{name}`: `RATE` requires a finite `rate_per_second` greater than 0, {}",
                    instead(rate)
                ));
            }
            if definition.burst.unwrap_or(0) == 0 {
                found.push(format!(
                    "quota `{name}`: `RATE` requires `burst` of at least 1, {}",
                    instead(definition.burst)
                ));
            }
            if let (Some(rate), Some(burst)) = (rate, definition.burst)
                && let Err(error @ (QuotaTermsError::RateTooFine | QuotaTermsError::RateOutOfRange)) =
                    RateTerms::new(rate, burst)
            {
                found.push(format!("quota `{name}`: {error}"));
            }
        }
        Ok(quota::Kind::Concurrency) => {
            if definition.max_in_flight.unwrap_or(0) == 0 {
                found.push(format!(
                    "quota `{name}`: `CONCURRENCY` requires `max_in_flight` of at least 1, {}",
                    instead(definition.max_in_flight)
                ));
            }
        }
        Ok(quota::Kind::Unspecified) => found.push(format!(
            "quota `{name}` has no `kind`; set `RATE` or `CONCURRENCY`"
        )),
        Err(_) => found.push(format!(
            "quota `{name}` has unknown `kind` {}",
            definition.kind
        )),
    }
    if quota::Mode::try_from(definition.mode).is_err() {
        found.push(format!(
            "quota `{name}` has unknown `mode` {}",
            definition.mode
        ));
    }
    found
}

#[cfg(test)]
#[path = "quotas_test.rs"]
mod quotas_test;
