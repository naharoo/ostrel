//! The number of command connections a benchmark node opens to Redis, when the environment asks for another one.

/// The environment variable that names the pool size of the nodes' Redis connections.
pub const POOL_SIZE_VARIABLE: &str = "OSTREL_BENCH_REDIS_POOL_SIZE";

/// The pool size `asked` names, the value of [`POOL_SIZE_VARIABLE`]; none when it is unset, which leaves the nodes on
/// their own default.
///
/// # Errors
///
/// A value that is not a positive number.
pub fn pool_size(asked: Option<&str>) -> Result<Option<u32>, String> {
    let Some(asked) = asked else {
        return Ok(None);
    };
    match asked.parse::<u32>() {
        Ok(0) => Err(format!(
            "{POOL_SIZE_VARIABLE} is `{asked}`: a pool needs at least one connection"
        )),
        Ok(size) => Ok(Some(size)),
        Err(_not_a_number) => Err(format!(
            "{POOL_SIZE_VARIABLE} is `{asked}`, which is not a number"
        )),
    }
}

#[cfg(test)]
#[path = "pool_size_test.rs"]
mod pool_size_test;
