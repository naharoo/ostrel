//! Which failures of an `Invoke` prove the request was never written, so that submitting it again cannot
//! run the op twice.

use tonic::Status;

/// Whether `status`, as the channel returned it, proves that no byte of the request reached a node.
pub(crate) fn proves_never_written(_status: &Status) -> bool {
    false
}

#[cfg(test)]
#[path = "resubmission_test.rs"]
mod resubmission_test;
