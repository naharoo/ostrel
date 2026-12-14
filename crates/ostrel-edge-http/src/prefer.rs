//! The `Prefer` header of a request: the preferences the edge honours.

use std::time::Duration;

use axum::http::HeaderMap;
use axum::http::header::HeaderName;

const PREFER: HeaderName = HeaderName::from_static("prefer");

/// The longest a long-poll waits, whatever the caller asks for.
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(60);

/// What the request prefers of the ones the edge honours.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Prefer {
    /// Answer `202` once the call is admitted, without waiting for it.
    pub(crate) respond_async: bool,
    /// How long a read of a call waits for it to change, already capped.
    pub(crate) wait: Option<Duration>,
}

impl Prefer {
    /// The preferences of the request, every `Prefer` line read as one list. A preference with a value it
    /// cannot read is ignored, as a preference the edge does not understand is.
    pub(crate) fn of(headers: &HeaderMap) -> Self {
        let mut prefer = Self::default();
        for line in headers.get_all(PREFER) {
            let Ok(line) = line.to_str() else { continue };
            for item in line.split(',') {
                let preference = item.split(';').next().unwrap_or_default().trim();
                let (name, value) = match preference.split_once('=') {
                    Some((name, value)) => (name.trim(), Some(value.trim())),
                    None => (preference, None),
                };
                match (name.to_ascii_lowercase().as_str(), value) {
                    ("respond-async", None) => prefer.respond_async = true,
                    ("wait", Some(seconds)) if prefer.wait.is_none() => {
                        prefer.wait = seconds
                            .trim_matches('"')
                            .parse::<u64>()
                            .ok()
                            .map(|seconds| Duration::from_secs(seconds).min(MAX_WAIT));
                    }
                    _ => {}
                }
            }
        }
        prefer
    }
}

/// The value of `Preference-Applied` for a call answered without waiting for it.
pub(crate) fn applied_respond_async() -> &'static str {
    "respond-async"
}

/// The value of `Preference-Applied` for a read that waited up to `wait`.
pub(crate) fn applied_wait(wait: Duration) -> String {
    format!("wait={}", wait.as_secs())
}

#[cfg(test)]
#[path = "prefer_test.rs"]
mod prefer_test;
