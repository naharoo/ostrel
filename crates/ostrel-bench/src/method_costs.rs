//! What the Backend methods cost as the node sees them: the count and the seconds of
//! `ostrel_backend_requests_seconds` between two readings of `/metrics`, per method, told per call.

use std::collections::BTreeMap;

use ostrel_e2e::metrics::parse;

/// One Backend method between two readings: how often the node called it and the seconds the calls took in all,
/// from the node's request to the Backend's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct MethodCost {
    pub method: String,
    pub calls: f64,
    pub seconds: f64,
}

const SERIES: &str = "ostrel_backend_requests_seconds";

fn totals(report: &str) -> BTreeMap<String, (f64, f64)> {
    let samples = parse(report);
    let mut totals = BTreeMap::new();
    for sample in &samples {
        let Some(method) = sample.label("method") else {
            continue;
        };
        let slot = totals.entry(method.to_owned()).or_insert((0.0, 0.0));
        if sample.name == format!("{SERIES}_count") {
            slot.0 += sample.value;
        } else if sample.name == format!("{SERIES}_sum") {
            slot.1 += sample.value;
        }
    }
    totals
}

/// The cost of each method that was called between `before` and `after`, the most expensive first.
#[must_use]
pub fn method_costs(before: &str, after: &str) -> Vec<MethodCost> {
    let earlier = totals(before);
    let mut costs: Vec<MethodCost> = totals(after)
        .into_iter()
        .filter_map(|(method, (calls, seconds))| {
            let (calls_before, seconds_before) = earlier.get(&method).copied().unwrap_or_default();
            let calls = calls - calls_before;
            (calls > 0.0).then_some(MethodCost {
                method,
                calls,
                seconds: seconds - seconds_before,
            })
        })
        .collect();
    costs.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    costs
}

/// One line per method: the calls and the milliseconds it took per call of the window, and per call of the method.
#[must_use]
pub fn method_lines(costs: &[MethodCost], window_calls: u64) -> Vec<String> {
    if window_calls == 0 {
        return Vec::new();
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "counts far below 2^52 are exact as floats"
    )]
    let window = window_calls as f64;
    costs
        .iter()
        .map(|cost| {
            format!(
                "backend method {}: {:.2} calls and {:.3} ms per call of the window, {:.3} ms per call of the method",
                cost.method,
                cost.calls / window,
                cost.seconds * 1_000.0 / window,
                cost.seconds * 1_000.0 / cost.calls
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "method_costs_test.rs"]
mod method_costs_test;
