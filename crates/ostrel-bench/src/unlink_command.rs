//! `ostrel-bench unlink --backend-url-env <name> --key-prefix <prefix>`: the unlink of the reset, run by the script
//! of the bench environment once for each prefix.

use crate::prefix_unlink::{UnlinkError, unlink_prefix};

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

const URL_ENV_FLAG: &str = "--backend-url-env";
const KEY_PREFIX_FLAG: &str = "--key-prefix";

impl UnlinkArgs {
    /// The arguments after `unlink`: each flag once, in either order, with its value.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, UnlinkArgsError> {
        let mut url_env = None;
        let mut key_prefix = None;
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            let slot = match flag.as_str() {
                URL_ENV_FLAG => &mut url_env,
                KEY_PREFIX_FLAG => &mut key_prefix,
                _unknown => return Err(UnlinkArgsError::Unknown(flag)),
            };
            let value = args
                .next()
                .ok_or_else(|| UnlinkArgsError::NoValue(flag.clone()))?;
            if slot.replace(value).is_some() {
                return Err(UnlinkArgsError::Repeated(flag));
            }
        }
        Ok(Self {
            url_env: url_env.ok_or_else(|| UnlinkArgsError::Missing(URL_ENV_FLAG.to_owned()))?,
            key_prefix: key_prefix
                .ok_or_else(|| UnlinkArgsError::Missing(KEY_PREFIX_FLAG.to_owned()))?,
        })
    }
}

/// Unlinks every key under the prefix `args` name, at the Backend whose url is in the variable they name, and
/// answers the line to print.
pub async fn run(
    args: impl IntoIterator<Item = String>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, UnlinkCommandError> {
    let UnlinkArgs {
        url_env,
        key_prefix,
    } = UnlinkArgs::parse(args)?;
    let url = env(&url_env)
        .filter(|url| !url.is_empty())
        .ok_or(UnlinkCommandError::UrlUnreadable(url_env))?;
    let unlinked = unlink_prefix(&url, &key_prefix).await?;
    Ok(format!("unlinked {unlinked} keys under `{key_prefix}`"))
}

#[cfg(test)]
#[path = "unlink_command_test.rs"]
mod unlink_command_test;
