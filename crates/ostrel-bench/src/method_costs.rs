//! What the Backend methods cost as the node sees them: the count and the seconds of
//! `ostrel_backend_requests_seconds` between two readings of `/metrics`, per method, told per call.

/// One Backend method between two readings: how often the node called it and the seconds the calls took in all,
/// from the node's request to the Backend's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct MethodCost {
    pub method: String,
    pub calls: f64,
    pub seconds: f64,
}

/// The cost of each method that was called between `before` and `after`, the most expensive first.
#[must_use]
pub fn method_costs(before: &str, after: &str) -> Vec<MethodCost> {
    let _ = (before, after);
    Vec::new()
}

/// One line per method: the calls and the milliseconds it took per call of the window, and per call of the method.
#[must_use]
pub fn method_lines(costs: &[MethodCost], window_calls: u64) -> Vec<String> {
    let _ = (costs, window_calls);
    Vec::new()
}

#[cfg(test)]
#[path = "method_costs_test.rs"]
mod method_costs_test;
