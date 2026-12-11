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
struct Version<'text> {
    major: u64,
    minor: u64,
    patch: u64,
    /// The identifiers after the `-` of a pre-release, without the build metadata.
    pre_release: Option<&'text [u8]>,
}

/// The first dot-separated identifier of `text`, and what follows its dot.
const fn identifier(text: &[u8]) -> (&[u8], &[u8]) {
    let (first, tail) = split_before(text, b'.');
    match tail {
        [b'.', after @ ..] => (first, after),
        _ => (first, tail),
    }
}

/// `text` up to the first `separator`, and from it.
const fn split_before(text: &[u8], separator: u8) -> (&[u8], &[u8]) {
    let mut end = 0;
    let mut scan = text;
    while let [byte, tail @ ..] = scan {
        if *byte == separator {
            break;
        }
        end += 1;
        scan = tail;
    }
    text.split_at(end)
}

const fn is_numeric(identifier: &[u8]) -> bool {
    let mut rest = identifier;
    while let [byte, tail @ ..] = rest {
        if !byte.is_ascii_digit() {
            return false;
        }
        rest = tail;
    }
    true
}

/// -1, 0 or 1 as `left` is below, equal to or above `right`, bytewise.
const fn compare_bytes(left: &[u8], right: &[u8]) -> i8 {
    let (mut left, mut right) = (left, right);
    while let ([own, left_tail @ ..], [other, right_tail @ ..]) = (left, right) {
        if *own != *other {
            return if *own < *other { -1 } else { 1 };
        }
        left = left_tail;
        right = right_tail;
    }
    match (left.is_empty(), right.is_empty()) {
        (true, true) => 0,
        (true, false) => -1,
        (false, _) => 1,
    }
}

/// Semver's order of two identifiers: numbers by value and below the others, which go bytewise.
const fn compare_identifiers(left: &[u8], right: &[u8]) -> i8 {
    match (is_numeric(left), is_numeric(right)) {
        (true, true) => {
            if left.len() == right.len() {
                compare_bytes(left, right)
            } else if left.len() < right.len() {
                -1
            } else {
                1
            }
        }
        (true, false) => -1,
        (false, true) => 1,
        (false, false) => compare_bytes(left, right),
    }
}

/// Semver's order of two pre-releases: identifier by identifier, the shorter first when the rest is equal.
const fn compare_pre_releases(mut left: &[u8], mut right: &[u8]) -> i8 {
    loop {
        match (left.is_empty(), right.is_empty()) {
            (true, true) => return 0,
            (true, false) => return -1,
            (false, true) => return 1,
            (false, false) => {}
        }
        let (left_first, left_rest) = identifier(left);
        let (right_first, right_rest) = identifier(right);
        let order = compare_identifiers(left_first, right_first);
        if order != 0 {
            return order;
        }
        left = left_rest;
        right = right_rest;
    }
}

impl Version<'_> {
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
        match (self.pre_release, bound.pre_release) {
            (_, None) | (None, Some(_)) => true,
            (Some(own), Some(lowest)) => compare_pre_releases(own, lowest) >= 0,
        }
    }

    const fn below(self, bound: Self) -> bool {
        !self.at_least(bound)
    }

    const fn is_of_release(self, other: Self) -> bool {
        self.major == other.major && self.minor == other.minor && self.patch == other.patch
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
            pre_release: None,
        }
    }

    /// Cargo's rule: a pre-release runtime is admitted only by a range whose bound names a pre-release of the
    /// same release, so a pre-release of the next breaking line, or of a later release, is never in a range
    /// that did not ask for it.
    const fn in_range_from(self, lower: Self) -> bool {
        if self.pre_release.is_some() && !(lower.pre_release.is_some() && self.is_of_release(lower))
        {
            return false;
        }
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

/// Whether `text` is the identifiers of a pre-release: dot-separated, none empty, of letters, digits and `-`.
const fn is_pre_release(text: &[u8]) -> bool {
    let mut rest = text;
    loop {
        let (first, tail) = identifier(rest);
        if first.is_empty() {
            return false;
        }
        let mut characters = first;
        while let [byte, more @ ..] = characters {
            if !byte.is_ascii_alphanumeric() && *byte != b'-' {
                return false;
            }
            characters = more;
        }
        if tail.is_empty() {
            return rest.len() == first.len();
        }
        rest = tail;
    }
}

/// `MAJOR.MINOR.PATCH`, with a `-` pre-release after it. A runtime may also carry build metadata, which no range
/// does.
const fn version(text: &[u8], build_allowed: bool) -> Option<Version<'_>> {
    let Some((major, [b'.', rest @ ..])) = number(text) else {
        return None;
    };
    let Some((minor, [b'.', rest @ ..])) = number(rest) else {
        return None;
    };
    let Some((patch, rest)) = number(rest) else {
        return None;
    };
    let (pre_release, rest) = match rest {
        [b'-', after @ ..] => {
            let (pre, tail) = split_before(after, b'+');
            if !is_pre_release(pre) {
                return None;
            }
            (Some(pre), tail)
        }
        _ => (None, rest),
    };
    let rest_is_allowed = match rest {
        [] => true,
        [b'+', ..] => build_allowed,
        _ => false,
    };
    if !rest_is_allowed {
        return None;
    }
    Some(Version {
        major,
        minor,
        patch,
        pre_release,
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
/// A stub declares the runtime versions it reads the gateway protocol for as a caret range, `^MAJOR.MINOR.PATCH`
/// with an optional `-` pre-release, a pre-release runtime being admitted only by a range that names a pre-release of
/// its release (Cargo's rule). A stub evaluates this at compile time, so a stub built for another release of this runtime does not build.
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
            panic!(
                "the generated code declares no runtime range of the form ^MAJOR.MINOR.PATCH[-PRE]"
            )
        }
        Admission::MalformedRuntime => panic!("the linked ostrel-sdk has no version"),
    }
}

#[cfg(test)]
#[path = "runtime_range_test.rs"]
mod runtime_range_test;
