//! The commands in a chunk a Redis client wrote, for a relay that has to find one among several.
//!
//! A client's multiplexed connection pipelines the commands of concurrent callers, so what one read of the relay
//! returns is any number of commands, the one a scenario looks for in any position.

/// The commands of `chunk` in order, each as the bytes it was written in: a RESP array of bulk strings. A chunk
/// that does not begin with one is a single command, and so is what follows the last complete command: a command
/// the client wrote across two reads is yielded as the part this read holds.
pub fn commands(chunk: &[u8]) -> Vec<&[u8]> {
    let mut commands = Vec::new();
    let mut rest = chunk;
    while !rest.is_empty() {
        let length = complete_command_length(rest).unwrap_or(rest.len());
        let (command, after) = rest.split_at(length);
        commands.push(command);
        rest = after;
    }
    commands
}

/// How many bytes the command at the start of `bytes` takes, or `None` where it is not a complete RESP array of
/// bulk strings.
fn complete_command_length(bytes: &[u8]) -> Option<usize> {
    let (count, mut at) = number_after(bytes, b'*', 0)?;
    for _ in 0..count {
        let (length, after_header) = number_after(bytes, b'$', at)?;
        at = after_header.checked_add(length)?.checked_add(2)?;
        if at > bytes.len() {
            return None;
        }
    }
    Some(at)
}

/// The number written after `prefix` at `at` and up to the next `\r\n`, and where the line ends.
fn number_after(bytes: &[u8], prefix: u8, at: usize) -> Option<(usize, usize)> {
    let line = bytes.get(at..)?;
    let digits = line.strip_prefix(&[prefix])?;
    let end = digits.windows(2).position(|pair| pair == b"\r\n")?;
    let number = std::str::from_utf8(digits.get(..end)?).ok()?.parse().ok()?;
    Some((number, at + 1 + end + 2))
}

/// Whether `matching` answers true for any command of `chunk`.
pub fn any_command(chunk: &[u8], matching: impl Fn(&[u8]) -> bool) -> bool {
    commands(chunk).into_iter().any(matching)
}

#[cfg(test)]
#[path = "resp_test.rs"]
mod resp_test;
