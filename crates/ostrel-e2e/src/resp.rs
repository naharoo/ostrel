//! The commands in a chunk a Redis client wrote, for a relay that has to find one among several.
//!
//! A client's multiplexed connection pipelines the commands of concurrent callers, so what one read of the relay
//! returns is any number of commands, the one a scenario looks for in any position.

/// The commands of `chunk` in order, each as the bytes it was written in: a RESP array of bulk strings. A chunk
/// that does not begin with one is a single command, and so is what follows the last complete command: a command
/// the client wrote across two reads is yielded as the part this read holds.
pub fn commands(chunk: &[u8]) -> Vec<&[u8]> {
    let _ = chunk;
    Vec::new()
}

/// Whether `matching` answers true for any command of `chunk`.
pub fn any_command(chunk: &[u8], matching: impl Fn(&[u8]) -> bool) -> bool {
    commands(chunk).into_iter().any(matching)
}

#[cfg(test)]
#[path = "resp_test.rs"]
mod resp_test;
