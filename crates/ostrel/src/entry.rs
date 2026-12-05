//! Where the process starts.

use std::io::{Read, Write};
use std::process::ExitCode;

use clap::Parser as _;
use ostrel_config::SecretSource;

use crate::cli::Cli;
use crate::io::Io;
use crate::run::{Exit, run};
use crate::telemetry;

/// What clap leaves the process with when the command line itself is wrong.
const USAGE: u8 = 2;

/// Runs the binary.
///
/// Nothing above this reads the command line, which is where a dispatch on the file name in `argv[0]`
/// belongs: a protoc plugin invocation carries no Ostrel subcommand at all, so it has to be recognised and
/// served before clap is given the arguments.
pub fn start() -> ExitCode {
    let cli = match Cli::try_parse_from(std::env::args_os()) {
        Ok(cli) => cli,
        Err(usage) => {
            let printed = usage.print();
            let code = u8::try_from(usage.exit_code()).unwrap_or(USAGE);
            return match printed {
                Ok(()) => ExitCode::from(code),
                Err(_unwritable) => ExitCode::from(USAGE),
            };
        }
    };
    if let Err(installed) = telemetry::install(cli.log_format, cli.log_level) {
        return refused(&installed);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(unavailable) => return refused(&unavailable),
    };
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let mut input = std::io::stdin().lock();
    let exit = runtime.block_on(run(
        &cli,
        &mut Io {
            out: &mut out,
            err: &mut err,
            input: &mut input,
            secrets: SecretSource::PROCESS,
        },
    ));
    ExitCode::from(exit)
}

/// Reports what kept the process from running at all, before there is a logger or a runtime to report with.
fn refused(refusal: &dyn std::fmt::Display) -> ExitCode {
    let mut err = std::io::stderr().lock();
    if writeln!(err, "{refusal}").is_err() {
        return ExitCode::from(Exit::Failed.code());
    }
    ExitCode::from(Exit::Failed.code())
}

/// Keeps the trait bounds the streams of [`Io`] need in sight of this module.
const fn _streams(_out: &dyn Write, _input: &dyn Read) {}

#[cfg(test)]
#[path = "entry_test.rs"]
mod entry_test;
