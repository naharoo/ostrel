//! What a refused call of the harness tells: the error of the operating system below it, if there is one.

use std::error::Error;

/// A call or connection that did not go through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub os_error: Option<i32>,
    /// The node answered the status `UNAUTHENTICATED`.
    pub unauthenticated: bool,
    pub text: String,
}

/// The first error of the operating system below `error`, whether a status of it is `UNAUTHENTICATED`, and the
/// text of `error` itself.
pub fn refusal_of(error: &(dyn Error + 'static)) -> Refused {
    let mut os_error = None;
    let mut unauthenticated = false;
    let mut chain = Some(error);
    while let Some(link) = chain {
        os_error = os_error.or_else(|| {
            link.downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error)
        });
        unauthenticated |= link
            .downcast_ref::<tonic::Status>()
            .is_some_and(|status| status.code() == tonic::Code::Unauthenticated);
        chain = link.source();
    }
    Refused {
        os_error,
        unauthenticated,
        text: error.to_string(),
    }
}

#[cfg(test)]
#[path = "refusal_test.rs"]
mod refusal_test;
