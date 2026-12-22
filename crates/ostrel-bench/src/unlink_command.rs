//! `ostrel-bench unlink --backend-url-env <name> --key-prefix <prefix>`: the unlink of the reset, run by the script
//! of the bench environment once for each prefix.

use crate::prefix_unlink::UnlinkError;

/// Why the command line of `unlink` is not one that runs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnlinkArgsError {
    #[error("`{0}` is not an argument of unlink")]
    Unknown(String),
    #[error("`{0}` needs a value")]
    NoValue(String),
    #[error("`{0}` is given twice")]
    Repeated(String),
    #[error("`{0}` is not given")]
    Missing(String),
}

/// Why the unlink did not run to its end.
#[derive(Debug, thiserror::Error)]
pub enum UnlinkCommandError {
    #[error(transparent)]
    Args(#[from] UnlinkArgsError),
    #[error("the variable `{0}` holds no Backend url: it is unset or empty")]
    UrlUnreadable(String),
    #[error(transparent)]
    Unlink(#[from] UnlinkError),
}

/// What `unlink` is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlinkArgs {
    pub url_env: String,
    pub key_prefix: String,
}

impl UnlinkArgs {
    /// The arguments after `unlink`.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, UnlinkArgsError> {
        let first = args.into_iter().next().unwrap_or_default();
        Err(UnlinkArgsError::Unknown(first))
    }
}

/// Unlinks what `args` name and answers the line to print.
pub async fn run(
    args: impl IntoIterator<Item = String>,
    _env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, UnlinkCommandError> {
    Ok(UnlinkArgs::parse(args).map(|_parsed| String::new())?)
}

#[cfg(test)]
#[path = "unlink_command_test.rs"]
mod unlink_command_test;
