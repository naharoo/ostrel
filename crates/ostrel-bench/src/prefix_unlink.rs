//! The unlink of the reset: every key under the key prefix of the cluster, by `SCAN` and `UNLINK`, and no other key.

#[derive(Debug, thiserror::Error)]
pub enum UnlinkError {
    #[error("an empty key prefix would unlink every key of the Backend: refused")]
    EmptyPrefix,
    #[error("the Backend url is not one: {0}")]
    Url(String),
    #[error("the Backend failed the unlink: {0}")]
    Backend(String),
}

/// Unlinks every key that begins with `prefix` and answers how many it unlinked.
pub async fn unlink_prefix(_url: &str, _prefix: &str) -> Result<u64, UnlinkError> {
    Err(UnlinkError::Backend(String::new()))
}

#[cfg(test)]
#[path = "prefix_unlink_test.rs"]
mod prefix_unlink_test;
