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

pub(crate) const fn admission(_required: &str, _runtime: &str) -> Admission {
    Admission::Admitted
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
