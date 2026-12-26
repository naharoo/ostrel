//! Figures told per call, in tenths of a unit, from totals a window counted.

/// Why a figure per call cannot be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PerCallError {
    #[error("a figure per call was asked of a window of no calls")]
    NoCalls,
    #[error("the machine counts no ticks in a second: CPU time cannot be told in microseconds")]
    NoTicksPerSecond,
}

/// `total` over `calls`, in tenths and rounded down, as `<units>.<tenth>`.
///
/// # Errors
///
/// No calls.
pub fn tenths(total: u64, calls: u64) -> Result<String, PerCallError> {
    if calls == 0 {
        return Err(PerCallError::NoCalls);
    }
    let tenths = u128::from(total) * 10 / u128::from(calls);
    Ok(format!("{}.{}", tenths / 10, tenths % 10))
}

/// The line that tells the CPU a node used for each of `calls` calls of `over`, from the clock `ticks` its process
/// used, `per_second` of which make a second.
///
/// # Errors
///
/// No calls, or no ticks in a second.
pub fn node_cpu_line(
    over: &str,
    ticks: u64,
    per_second: u64,
    calls: u64,
) -> Result<String, PerCallError> {
    if calls == 0 {
        return Err(PerCallError::NoCalls);
    }
    if per_second == 0 {
        return Err(PerCallError::NoTicksPerSecond);
    }
    let tenths = u128::from(ticks) * 10_000_000 / (u128::from(per_second) * u128::from(calls));
    Ok(format!(
        "node CPU per call over {over}: {}.{} us ({ticks} ticks of {per_second} a second over {calls} calls)",
        tenths / 10,
        tenths % 10
    ))
}

#[cfg(test)]
#[path = "per_call_test.rs"]
mod per_call_test;
