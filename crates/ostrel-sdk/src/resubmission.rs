//! Which failures of an `Invoke` prove the request was never written, so that submitting it again cannot
//! run the op twice.

use std::error::Error;

use h2::Reason;
use tonic::Status;

use crate::channel::Unwritten;

/// Whether `status`, as the channel returned it, proves that no byte of the request reached a node: the
/// connection could not be made or the connection handed the request back unwritten, or the peer reset the stream `REFUSED_STREAM`, which HTTP/2 defines as not
/// processed. Any other failure, a `GOAWAY` included, may follow a request a node ran, so it proves nothing.
pub(crate) fn proves_never_written(status: &Status) -> bool {
    let mut link = Error::source(status);
    while let Some(error) = link {
        if error.is::<Unwritten>() || is_refused_stream(error) {
            return true;
        }
        link = error.source();
    }
    false
}

fn is_refused_stream(error: &(dyn Error + 'static)) -> bool {
    error.downcast_ref::<h2::Error>().is_some_and(|reset| {
        reset.is_reset() && reset.is_remote() && reset.reason() == Some(Reason::REFUSED_STREAM)
    })
}

#[cfg(test)]
#[path = "resubmission_test.rs"]
mod resubmission_test;
