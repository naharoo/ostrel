//! A read of the Backend a party waits on, made once more when it failed.

use std::future::Future;

use ostrel_backend::BackendError;

/// Reads the Backend through `read`, and once more if it failed. A read changes nothing, so asking again can
/// only find what the first could not: after a failure the Backend's connection pool has replaced the connection
/// that failed, so the second read goes to one that was made since. What the second read answers is the answer,
/// whether it is a value or the failure.
pub(crate) async fn read_once_more<T, Reading>(
    read: impl Fn() -> Reading,
) -> Result<T, BackendError>
where
    Reading: Future<Output = Result<T, BackendError>>,
{
    match read().await {
        Ok(answer) => Ok(answer),
        Err(_first) => read().await,
    }
}

#[cfg(test)]
#[path = "backend_read_test.rs"]
mod backend_read_test;
