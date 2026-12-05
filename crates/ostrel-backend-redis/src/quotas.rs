use std::time::Duration;

use ostrel_backend::Result;
use ostrel_backend::types::{Admission, QuotaTerms};

use crate::dedup::hex;
use crate::reply::Fields;
use crate::scripts::ScriptArgs;

/// Appends what `admit` is told of a call's quotas: their count, then each as its kind, name, the hex of its key
/// and two numbers: a rate's emission interval and tolerance in microseconds, a concurrency limit and zero.
pub(crate) fn push_args(quotas: &[QuotaTerms], args: ScriptArgs) -> ScriptArgs {
    quotas.iter().fold(args.text(quotas.len()), |args, quota| {
        let args = args
            .text(kind(quota))
            .text(quota.name())
            .text(hex(&quota.key_hash()));
        match quota {
            QuotaTerms::Rate { terms, .. } => args
                .text(terms.interval_micros())
                .text(terms.tolerance_micros()),
            QuotaTerms::Concurrency { max_in_flight, .. } => args.text(max_in_flight).text(0),
        }
    })
}

fn kind(quota: &QuotaTerms) -> &'static str {
    match quota {
        QuotaTerms::Rate { .. } => "rate",
        QuotaTerms::Concurrency { .. } => "slots",
    }
}

/// Reads what follows the `throttled` tag of `admit`'s reply: the quota that refused the call and the
/// microseconds to wait.
pub(crate) fn throttled(reply: &mut Fields) -> Result<Admission> {
    let quota = reply.text()?;
    let retry_after = reply.number::<u64>()?;
    Ok(Admission::Throttled {
        quota,
        retry_after: Duration::from_micros(retry_after),
    })
}

#[cfg(test)]
#[path = "quotas_test.rs"]
mod quotas_test;
