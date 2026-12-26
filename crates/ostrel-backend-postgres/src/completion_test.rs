use ostrel_backend::types::{AppErrorBlobError, NextError};
use ostrel_values::Ts;

use super::*;

#[test]
fn every_refusal_of_a_completion_is_an_invalid_request() {
    let refusals = [
        CompleteError::KeepsAttemptLive,
        CompleteError::AppError(AppErrorBlobError::Undecodable),
        CompleteError::Continuation(NextError::BeyondTimeRange {
            at: Ts::try_from(1).unwrap(),
        }),
    ];

    for refusal in refusals {
        let error: BackendError = refusal.clone().into();
        assert!(
            matches!(&error, BackendError::Invalid { detail } if *detail == refusal.to_string()),
            "{error:?}"
        );
    }
}
