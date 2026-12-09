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
    pre_release: bool,
}

impl Version {
    /// Semver order: a pre-release is below the release it precedes, and build metadata does not count.
    const fn at_least(self, bound: Self) -> bool {
        if self.major != bound.major {
            return self.major > bound.major;
        }
        if self.minor != bound.minor {
            return self.minor > bound.minor;
        }
        if self.patch != bound.patch {
            return self.patch > bound.patch;
        }
        !self.pre_release || bound.pre_release
    }

    const fn below(self, bound: Self) -> bool {
        !self.at_least(bound)
    }

    /// The first release outside the caret range that starts at `self`: the next one of the line of releases
    /// whose leftmost non-zero number is the same.
    const fn end_of_caret_range(self) -> Self {
        let (major, minor, patch) = if self.major > 0 {
            (self.major + 1, 0, 0)
        } else if self.minor > 0 {
            (0, self.minor + 1, 0)
        } else {
            (0, 0, self.patch + 1)
        };
        Self {
            major,
            minor,
            patch,
            pre_release: false,
        }
    }

    const fn in_range_from(self, lower: Self) -> bool {
        self.at_least(lower) && self.below(lower.end_of_caret_range())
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
        pre_release: matches!(rest, [b'-', ..]),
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
