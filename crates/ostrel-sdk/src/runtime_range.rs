//! The range of runtime versions a generated stub declares, and the check that the runtime linked is in it.

use crate::client::SDK_VERSION;

/// What a range says of a runtime version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admission {
    Admitted,
    Outside,
    MalformedRange,
    MalformedRuntime,
}

#[derive(Clone, Copy)]
struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    const fn at_least(self, bound: Self) -> bool {
        if self.major != bound.major {
            return self.major > bound.major;
        }
        if self.minor != bound.minor {
            return self.minor > bound.minor;
        }
        self.patch >= bound.patch
    }

    /// Whether this version is in the caret range that starts at `lower`: what semver says it is, a range that
    /// holds the line of releases whose leftmost non-zero number is the same.
    const fn in_range_from(self, lower: Self) -> bool {
        if !self.at_least(lower) {
            return false;
        }
        if lower.major > 0 {
            return self.major == lower.major;
        }
        if lower.minor > 0 {
            return self.major == 0 && self.minor == lower.minor;
        }
        self.major == 0 && self.minor == 0 && self.patch == lower.patch
    }
}

/// The digits at the start of `text`, and what follows them; nothing when there is none or they do not fit.
const fn number(text: &[u8]) -> Option<(u64, &[u8])> {
    let mut rest = text;
    let mut value: u64 = 0;
    let mut digits = 0;
    while let [digit @ b'0'..=b'9', tail @ ..] = rest {
        value = match value.checked_mul(10) {
            Some(shifted) => match shifted.checked_add((*digit - b'0') as u64) {
                Some(next) => next,
                None => return None,
            },
            None => return None,
        };
        rest = tail;
        digits += 1;
    }
    if digits == 0 {
        None
    } else {
        Some((value, rest))
    }
}

/// `MAJOR.MINOR.PATCH`. A runtime may carry a pre-release or build suffix, which no range does.
const fn version(text: &[u8], suffix_allowed: bool) -> Option<Version> {
    let Some((major, [b'.', rest @ ..])) = number(text) else {
        return None;
    };
    let Some((minor, [b'.', rest @ ..])) = number(rest) else {
        return None;
    };
    let Some((patch, rest)) = number(rest) else {
        return None;
    };
    let rest_is_allowed = match rest {
        [] => true,
        [b'-' | b'+', ..] => suffix_allowed,
        _ => false,
    };
    if !rest_is_allowed {
        return None;
    }
    Some(Version {
        major,
        minor,
        patch,
    })
}

pub(crate) const fn admission(required: &str, runtime: &str) -> Admission {
    let [b'^', range @ ..] = required.as_bytes() else {
        return Admission::MalformedRange;
    };
    let Some(lower) = version(range, false) else {
        return Admission::MalformedRange;
    };
    let Some(linked) = version(runtime.as_bytes(), true) else {
        return Admission::MalformedRuntime;
    };
    if linked.in_range_from(lower) {
        Admission::Admitted
    } else {
        Admission::Outside
    }
}

/// Fails the build of generated code that needs another runtime than the one linked.
///
/// A stub declares the runtime versions it reads the gateway protocol for as a caret range, `^MAJOR.MINOR.PATCH`,
/// and evaluates this at compile time, so a stub built for another release of this runtime does not build.
///
/// ```
/// const _: () = ostrel_sdk::require_runtime(concat!("^", env!("CARGO_PKG_VERSION")));
/// ```
///
/// A range the linked runtime is below, above or that is no range is a compile error:
///
/// ```compile_fail,E0080
/// const _: () = ostrel_sdk::require_runtime("^99.0.0");
/// ```
///
/// ```compile_fail,E0080
/// const _: () = ostrel_sdk::require_runtime("^0.0.1");
/// ```
///
/// ```compile_fail,E0080
/// const _: () = ostrel_sdk::require_runtime(">=0.1");
/// ```
#[expect(
    clippy::panic,
    reason = "evaluated at compile time, where a panic is the build error this function exists to raise"
)]
pub const fn require_runtime(required: &str) {
    match admission(required, SDK_VERSION) {
        Admission::Admitted => {}
        Admission::Outside => {
            panic!("the generated code needs another version of ostrel-sdk than the one linked")
        }
        Admission::MalformedRange => {
            panic!("the generated code declares no runtime range of the form ^MAJOR.MINOR.PATCH")
        }
        Admission::MalformedRuntime => panic!("the linked ostrel-sdk has no version"),
    }
}

#[cfg(test)]
#[path = "runtime_range_test.rs"]
mod runtime_range_test;
