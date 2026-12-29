//! The weight a benchmark node gives the groups it holds a registration with, when the environment asks to force the
//! combined step of dispatch and claim.

/// The environment variable that names the `housekeeping.local_group_weight` of the nodes.
pub const LOCAL_WEIGHT_VARIABLE: &str = "OSTREL_BENCH_LOCAL_GROUP_WEIGHT";

/// The weight `asked` names, the value of [`LOCAL_WEIGHT_VARIABLE`]; none when it is unset, which leaves the nodes
/// drawing no group by locality.
///
/// # Errors
///
/// A value that is not a number.
pub fn local_weight(asked: Option<&str>) -> Result<Option<u32>, String> {
    let Some(asked) = asked else {
        return Ok(None);
    };
    asked.parse::<u32>().map(Some).map_err(|_not_a_number| {
        format!("{LOCAL_WEIGHT_VARIABLE} is `{asked}`, which is not a number")
    })
}

#[cfg(test)]
#[path = "local_weight_test.rs"]
mod local_weight_test;
