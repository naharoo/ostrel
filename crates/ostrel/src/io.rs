//! Where a subcommand reads and writes.

use std::io::{Read, Write};

use ostrel_config::SecretSource;

/// The streams and the secret sources one run of a subcommand uses: the process's own in the binary,
/// buffers and scripted sources in tests.
pub struct Io<'a> {
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
    pub input: &'a mut dyn Read,
    pub secrets: SecretSource<'a>,
}
