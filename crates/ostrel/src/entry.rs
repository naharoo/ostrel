//! Where the process starts.

use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use clap::Parser as _;
use ostrel_config::SecretSource;

use crate::cli::Cli;
use crate::io::Io;
use crate::node::DecorateBackend;
use crate::profiling;
use crate::run::{Exit, run_decorated};
use crate::telemetry;

/// What clap leaves the process with when the command line itself is wrong.
const USAGE: u8 = 2;

/// The file name `protoc` and `buf` invoke the code generator under, which is the binary itself under
/// another name. Nothing else in the tree spells it.
pub const PLUGIN_NAME: &str = "protoc-gen-ostrel";

/// Runs the binary.
///
/// The dispatch on `argv[0]` comes before clap is given the arguments, because a plugin invocation
/// carries no Ostrel subcommand at all: its whole request is on stdin.
pub fn start() -> ExitCode {
    start_decorated(Box::new(|opened| opened))
}

/// Runs the binary like [`start`]; a node it serves runs on the Backend `decorate` makes of the one it opened.
pub fn start_decorated(decorate: DecorateBackend) -> ExitCode {
    if invoked_as_plugin(std::env::args_os().next().as_deref()) {
        return plugin();
    }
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
    let profile = match profiling::begin_from_environment() {
        Ok(profile) => profile,
        Err(refusal) => return refused(&refusal),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(unavailable) => return refused(&unavailable),
    };
    // Never `.lock()` these two: the logger writes to them from every thread of the runtime, and a guard held
    // by this thread for the whole run blocks each of those writes until the run ends.
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    let mut input = std::io::stdin().lock();
    let exit = runtime.block_on(run_decorated(
        &cli,
        &mut Io {
            out: &mut out,
            err: &mut err,
            input: &mut input,
            secrets: SecretSource::PROCESS,
        },
        decorate,
    ));
    if let Some(profile) = profile
        && let Err(unwritten) = profile.finish()
    {
        return refused(&unwritten);
    }
    ExitCode::from(exit)
}

/// Whether this process was invoked as the code generator.
///
/// Only the file name of `argv[0]` decides: `protoc` and `buf` invoke the plugin through a symlink or a
/// copy, so the path in front of the name is wherever an operator put it and says nothing.
fn invoked_as_plugin(program: Option<&OsStr>) -> bool {
    program
        .map(Path::new)
        .and_then(Path::file_name)
        .is_some_and(|name| name == OsStr::new(PLUGIN_NAME))
}

/// Serves one plugin invocation over this process's own stdin and stdout.
///
/// No logger is installed: `protoc` reads the response from stdout, and the only subscriber this binary
/// has writes there, which would make the response unreadable. Nothing on the generator's path logs, so
/// there is nothing to lose by it, and what goes wrong is either carried in the response itself or
/// written to stderr here.
fn plugin() -> ExitCode {
    let mut request = std::io::stdin().lock();
    let mut response = std::io::stdout().lock();
    match ostrel_codegen::plugin::run(&mut request, &mut response) {
        Ok(()) => ExitCode::from(Exit::Ok.code()),
        Err(refusal) => refused(&refusal),
    }
}

/// Reports what kept the process from running at all, before there is a logger or a runtime to report with.
fn refused(refusal: &dyn std::fmt::Display) -> ExitCode {
    let mut err = std::io::stderr().lock();
    // Nothing is left to report to when the error stream itself cannot be written.
    drop(writeln!(err, "{refusal}"));
    ExitCode::from(Exit::Failed.code())
}

#[cfg(test)]
#[path = "entry_test.rs"]
mod entry_test;
