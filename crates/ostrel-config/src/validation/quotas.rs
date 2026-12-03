use super::{Condition, Report, UniqueNames, ViolationKind};
use crate::{QuotaConfig, QuotaKind};

pub(super) fn check(quotas: &[QuotaConfig], report: &mut Report) {
    let mut names = UniqueNames::default();
    for (index, quota) in quotas.iter().enumerate() {
        let key = format!("quotas[{index}]");
        names.check(report, format!("{key}.name"), &quota.name);
        report.non_empty_list(format!("{key}.ops"), &quota.ops);
        check_kind_fields(&key, quota, report);
    }
}

fn check_kind_fields(key: &str, quota: &QuotaConfig, report: &mut Report) {
    let kind = quota.kind;
    let rate_key = format!("{key}.rate_per_second");
    let burst_key = format!("{key}.burst");
    let max_in_flight_key = format!("{key}.max_in_flight");
    match kind {
        QuotaKind::Rate => {
            match quota.rate_per_second {
                Some(rate) if !(rate.is_finite() && rate > 0.0) => {
                    report.push(rate_key, ViolationKind::NotPositive);
                }
                Some(_) => {}
                None => report.push(rate_key, required(kind)),
            }
            match quota.burst {
                Some(burst) => report.positive(burst_key, burst),
                None => report.push(burst_key, required(kind)),
            }
            if quota.max_in_flight.is_some() {
                report.push(max_in_flight_key, not_allowed(kind));
            }
        }
        QuotaKind::Concurrency => {
            if quota.rate_per_second.is_some() {
                report.push(rate_key, not_allowed(kind));
            }
            if quota.burst.is_some() {
                report.push(burst_key, not_allowed(kind));
            }
            match quota.max_in_flight {
                Some(max_in_flight) => report.positive(max_in_flight_key, max_in_flight),
                None => report.push(max_in_flight_key, required(kind)),
            }
        }
    }
}

fn required(kind: QuotaKind) -> ViolationKind {
    ViolationKind::Required {
        when: Condition::QuotaKindIs(kind),
    }
}

fn not_allowed(kind: QuotaKind) -> ViolationKind {
    ViolationKind::NotAllowed {
        when: Condition::QuotaKindIs(kind),
    }
}

#[cfg(test)]
#[path = "quotas_test.rs"]
mod quotas_test;
