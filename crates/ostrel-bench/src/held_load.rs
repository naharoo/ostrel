//! A steady unary load beside the held calls of the `connections` benchmark, and the line that tells what it cost.

/// The environment variable that asks for it: `<calls>x<in flight>`, for example `4000x64`.
pub const HELD_LOAD_VARIABLE: &str = "OSTREL_BENCH_HELD_LOAD";

/// The calls to make and how many of them to keep in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldLoad {
    pub calls: usize,
    pub in_flight: usize,
}

/// The load `asked` names, the value of [`HELD_LOAD_VARIABLE`]; none when it is unset.
///
/// # Errors
///
/// A value that is not `<calls>x<in flight>` with both positive.
pub fn held_load(asked: Option<&str>) -> Result<Option<HeldLoad>, String> {
    let Some(asked) = asked else {
        return Ok(None);
    };
    let refused = || {
        format!(
            "{HELD_LOAD_VARIABLE} is `{asked}`, not `<calls>x<in flight>` of two positive numbers"
        )
    };
    let (calls, in_flight) = asked.split_once('x').ok_or_else(refused)?;
    let number = |text: &str| text.parse::<usize>().ok().filter(|number| *number > 0);
    match (number(calls), number(in_flight)) {
        (Some(calls), Some(in_flight)) => Ok(Some(HeldLoad { calls, in_flight })),
        _unreadable => Err(refused()),
    }
}

/// What the node used over the window of `load` while `held` calls were held, per call, in microseconds.
#[must_use]
pub fn held_load_line(held: usize, load: HeldLoad, user_us: u64, system_us: u64) -> String {
    let calls = u64::try_from(load.calls).unwrap_or(u64::MAX);
    format!(
        "node CPU per call over {} calls at {} in flight with {held} calls held: {} us ({} user + {} system)",
        load.calls,
        load.in_flight,
        (user_us + system_us) / calls,
        user_us / calls,
        system_us / calls,
    )
}

#[cfg(test)]
#[path = "held_load_test.rs"]
mod held_load_test;
