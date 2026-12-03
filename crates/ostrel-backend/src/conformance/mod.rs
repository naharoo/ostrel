//! The conformance suite: the executable specification every Backend adapter must pass, with the fixture and
//! fault injection its tests use.
//!
//! An adapter runs the suite from its own tests with a [`BackendFactory`] and [`run_conformance!`]. Each
//! catalogue test is a public `async fn` named with its immutable catalogue code (`f1_…`), so the catalogue
//! maps one-to-one to tests.
//!
//! [`run_conformance!`]: crate::run_conformance

mod every_method;
mod factory;
mod faults;
mod faulty_backend;
mod fixture;
mod meta;
#[cfg(test)]
mod recording_backend;

pub use every_method::{MethodCall, call_every_method};
pub use factory::BackendFactory;
pub use faults::{Faults, InjectedFault};
pub use faulty_backend::FaultyBackend;
pub use fixture::{ConformanceFixture, conformance_start};
pub use meta::f1_now_is_monotonic_non_decreasing;

use crate::{BackendError, BoxError, ManualClockError};

/// Why a conformance test failed other than by a failed assertion.
#[derive(Debug, thiserror::Error)]
pub enum ConformanceError {
    #[error("the backend factory failed")]
    Factory {
        #[source]
        source: BoxError,
    },
    #[error(transparent)]
    Backend(#[from] BackendError),
    #[error(transparent)]
    Clock(#[from] ManualClockError),
}

/// Expands to one test per conformance catalogue entry, run against the Backends the given factory creates.
///
/// Invoke it once at the top level of an adapter's integration test, with an expression of a type implementing
/// [`BackendFactory`](crate::conformance::BackendFactory). The tests land in a module named `conformance`, so
/// `just conformance` selects them, and run on `tokio`, which the invoking crate must have as a dev-dependency
/// with the `rt` and `macros` features.
#[macro_export]
macro_rules! run_conformance {
    ($factory:expr) => {
        fn conformance_factory() -> impl $crate::conformance::BackendFactory {
            $factory
        }

        mod conformance {
            #[::tokio::test]
            async fn f1_now_is_monotonic_non_decreasing()
            -> ::std::result::Result<(), $crate::conformance::ConformanceError> {
                $crate::conformance::f1_now_is_monotonic_non_decreasing(
                    &super::conformance_factory(),
                )
                .await
            }
        }
    };
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
