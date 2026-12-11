//! The in-process profile of a node, written when it shuts down.
//!
//! A node built with the `profiling` feature samples its own threads while it runs when the environment names
//! a file in [`OUTPUT_VAR`], and writes the stacks it sampled to that file as folded stacks (one line per
//! distinct stack, `thread;root;...;leaf samples`, the format flame graph tools read). A node built without
//! the feature refuses to start where the variable is set, so a profile that was asked for is never silently
//! not taken.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The environment variable that names the file the profile is written to.
pub const OUTPUT_VAR: &str = "OSTREL_PROFILE_OUTPUT";

/// How many samples of CPU time a second the profiler takes.
#[cfg(feature = "profiling")]
const SAMPLES_PER_SECOND: i32 = 997;

/// The libraries inside which the profiler takes no sample, because it unwinds the stack inside the signal
/// handler with libgcc's unwinder, which is not safe to re-enter: a tick that lands in the unwinder itself
/// can deadlock the node, and the vdso's unwind data is wrong on some distributions. `libc` is left out so
/// that samples inside system calls are kept; with the glibc this node is built against, libgcc finds the
/// unwind data through the loader's lock-free lookup rather than its lock.
#[cfg(feature = "profiling")]
const BLOCKED_LIBRARIES: &[&str] = &["libgcc", "pthread", "vdso"];

/// Why the environment's request for a profile is refused.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    #[error(
        "{OUTPUT_VAR} is set to {path:?} but this binary was built without the `profiling` feature, so it would write no profile: unset it or build with `--features profiling`"
    )]
    NotBuilt { path: PathBuf },
    #[error("{OUTPUT_VAR} is set to the empty string, which names no file")]
    Empty,
}

/// Why a profile was not taken or not written.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error(transparent)]
    Request(#[from] RequestError),
    #[error("the profiler cannot be started: {0}")]
    Start(String),
    #[error("the profile cannot be built from the samples: {0}")]
    Report(String),
    #[error("the profile cannot be written to {}: {source}", path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// One distinct stack of one thread and how many samples found it there; its frames run from the root to the leaf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    pub thread: String,
    pub frames: Vec<String>,
    pub samples: u64,
}

/// The file the environment asks the profile to be written to, if it asks, given whether this binary can take one.
///
/// # Errors
///
/// A request this binary cannot honour: the variable is empty, or set in a binary built without profiling.
pub fn request(
    value: Option<OsString>,
    built_with_profiling: bool,
) -> Result<Option<PathBuf>, RequestError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_empty() {
        return Err(RequestError::Empty);
    }
    let path = PathBuf::from(value);
    if built_with_profiling {
        Ok(Some(path))
    } else {
        Err(RequestError::NotBuilt { path })
    }
}

/// The folded text of `stacks`: equal stacks of a thread added together, one line each, in a stable order.
pub fn folded(stacks: Vec<Stack>) -> String {
    let mut lines = std::collections::BTreeMap::<String, u64>::new();
    for stack in stacks {
        let mut line = clean(&stack.thread);
        for frame in &stack.frames {
            line.push(';');
            line.push_str(&clean(frame));
        }
        *lines.entry(line).or_default() += stack.samples;
    }
    lines
        .into_iter()
        .fold(String::new(), |mut text, (line, samples)| {
            text.push_str(&line);
            text.push(' ');
            text.push_str(&samples.to_string());
            text.push('\n');
            text
        })
}

/// A name the line format can hold: it has no `;` and no line break.
fn clean(name: &str) -> String {
    name.replace(';', ",").replace(['\n', '\r'], " ")
}

/// Writes `text` to `path`.
///
/// # Errors
///
/// The file cannot be written.
pub fn write(path: &Path, text: &str) -> Result<(), ProfileError> {
    std::fs::write(path, text).map_err(|source| ProfileError::Write {
        path: path.to_owned(),
        source,
    })
}

/// Starts profiling if the environment asks for it.
///
/// # Errors
///
/// The request is one this binary cannot honour, or the profiler cannot be started.
pub fn begin_from_environment() -> Result<Option<Profiler>, ProfileError> {
    let requested = request(std::env::var_os(OUTPUT_VAR), cfg!(feature = "profiling"))?;
    requested.map(Profiler::start).transpose()
}

/// A running profile that is written to its file when [`Profiler::finish`] is called.
#[cfg(feature = "profiling")]
pub struct Profiler {
    guard: pprof::ProfilerGuard<'static>,
    path: PathBuf,
}

#[cfg(feature = "profiling")]
impl Profiler {
    /// Starts sampling the threads of this process.
    ///
    /// # Errors
    ///
    /// The profiler cannot be started.
    pub fn start(path: PathBuf) -> Result<Self, ProfileError> {
        Self::start_blocking(path, BLOCKED_LIBRARIES)
    }

    /// As [`Profiler::start`], taking no sample inside the libraries named.
    ///
    /// # Errors
    ///
    /// The profiler cannot be started.
    pub fn start_blocking(path: PathBuf, blocked: &[&str]) -> Result<Self, ProfileError> {
        let guard = pprof::ProfilerGuardBuilder::default()
            .frequency(SAMPLES_PER_SECOND)
            .blocklist(blocked)
            .build()
            .map_err(|error| ProfileError::Start(error.to_string()))?;
        Ok(Self { guard, path })
    }

    /// The folded text of what has been sampled so far.
    ///
    /// # Errors
    ///
    /// The samples cannot be turned into a profile.
    pub fn folded(&self) -> Result<String, ProfileError> {
        self.stacks().map(folded)
    }

    /// Stops sampling and writes the profile to the file it was started on.
    ///
    /// # Errors
    ///
    /// The samples cannot be turned into a profile, or the file cannot be written.
    pub fn finish(self) -> Result<(), ProfileError> {
        let text = folded(self.stacks()?);
        write(&self.path, &text)
    }

    fn stacks(&self) -> Result<Vec<Stack>, ProfileError> {
        let report = self
            .guard
            .report()
            .build()
            .map_err(|error| ProfileError::Report(error.to_string()))?;
        Ok(report
            .data
            .iter()
            .map(|(sampled, count)| Stack {
                thread: sampled.thread_name_or_id(),
                frames: sampled
                    .frames
                    .iter()
                    .rev()
                    .flat_map(|frame| frame.iter().rev())
                    .map(pprof::Symbol::name)
                    .collect(),
                samples: u64::try_from(*count).unwrap_or(0),
            })
            .collect())
    }
}

/// What a binary built without the `profiling` feature has in place of a profiler: it is never started,
/// because the request for one is refused first.
#[cfg(not(feature = "profiling"))]
pub struct Profiler;

#[cfg(not(feature = "profiling"))]
impl Profiler {
    /// # Errors
    ///
    /// Always: this binary cannot profile.
    pub fn start(path: PathBuf) -> Result<Self, ProfileError> {
        Err(RequestError::NotBuilt { path }.into())
    }

    /// # Errors
    ///
    /// Never.
    #[expect(
        clippy::missing_const_for_fn,
        reason = "the same call as the profiling build's, which writes a file"
    )]
    pub fn finish(self) -> Result<(), ProfileError> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "profiling_test.rs"]
mod profiling_test;
