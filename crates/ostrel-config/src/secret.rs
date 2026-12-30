use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::{self, Deserialize, Deserializer, IgnoredAny, Unexpected};
use serde::ser::SerializeMap;

/// Where a secret is read from. The config file names the place, never the secret itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretRef {
    /// From the `foo_env` key: the name of an environment variable.
    Env(String),
    /// From the `foo_file` key: the path of a file.
    File(PathBuf),
}

/// How a secret's `foo`, `foo_env` and `foo_file` keys violate the reference rules.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretReferenceError {
    #[error(
        "`{secret}` must not hold a secret inline; reference it with `{secret}_env` or `{secret}_file`"
    )]
    Inline { secret: &'static str },
    #[error("set exactly one of `{secret}_env` and `{secret}_file`, not both")]
    BothSet { secret: &'static str },
    #[error("`shards` replaces `url_env` and `url_file`; set either the one or the others")]
    ShardsBesideUrl,
    #[error(
        "`{key}` is shared by every shard of backend.redis; set it once on backend.redis, not on a shard"
    )]
    SharedOption { key: &'static str },
    #[error("one of `{secret}_env` or `{secret}_file` is required")]
    Missing { secret: &'static str },
    #[error("`{secret}_env` must name an environment variable")]
    EmptyEnvName { secret: &'static str },
    #[error("`{secret}_file` must name a file")]
    EmptyFilePath { secret: &'static str },
    #[error("set exactly one of `hash`, `hash_env` and `hash_file`")]
    HashAmbiguous,
    #[error("one of `hash`, `hash_env` or `hash_file` is required")]
    HashMissing,
}

impl de::Expected for SecretReferenceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "a valid secret reference: {self}")
    }
}

/// Deserializes a section through its raw keys `K`, then checks its secret references. Reported as an
/// invalid value so the YAML location of the section is kept.
pub(crate) fn deserialize_checked<'de, D, K, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    K: Deserialize<'de>,
    T: TryFrom<K, Error = SecretReferenceError>,
{
    let keys = K::deserialize(deserializer)?;
    T::try_from(keys).map_err(|error| de::Error::invalid_value(Unexpected::Map, &error))
}

/// The `foo`, `foo_env` and `foo_file` keys of one secret as they appear in the file.
pub(crate) struct SecretKeys {
    inline: bool,
    env: Option<String>,
    file: Option<PathBuf>,
}

impl SecretKeys {
    pub(crate) fn new(
        inline: Option<IgnoredAny>,
        env: Option<String>,
        file: Option<PathBuf>,
    ) -> Self {
        Self {
            inline: inline.is_some(),
            env,
            file,
        }
    }

    /// Whether any of the three keys is present.
    pub(crate) fn is_set(&self) -> bool {
        self.inline || self.env.is_some() || self.file.is_some()
    }

    pub(crate) fn required(self, secret: &'static str) -> Result<SecretRef, SecretReferenceError> {
        self.optional(secret)?
            .ok_or(SecretReferenceError::Missing { secret })
    }

    pub(crate) fn optional(
        self,
        secret: &'static str,
    ) -> Result<Option<SecretRef>, SecretReferenceError> {
        if self.inline {
            return Err(SecretReferenceError::Inline { secret });
        }
        match (self.env, self.file) {
            (Some(_), Some(_)) => Err(SecretReferenceError::BothSet { secret }),
            (Some(env), None) if env.is_empty() => {
                Err(SecretReferenceError::EmptyEnvName { secret })
            }
            (Some(env), None) => Ok(Some(SecretRef::Env(env))),
            (None, Some(file)) if file.as_os_str().is_empty() => {
                Err(SecretReferenceError::EmptyFilePath { secret })
            }
            (None, Some(file)) => Ok(Some(SecretRef::File(file))),
            (None, None) => Ok(None),
        }
    }
}

/// The process environment and filesystem, as far as secret resolution reads them: two functions, so
/// tests pass closures over fixed values. [`SecretSource::PROCESS`] reads the real ones.
#[derive(Clone, Copy)]
pub struct SecretSource<'a> {
    pub env_var: &'a dyn Fn(&str) -> Option<OsString>,
    pub read_file: &'a dyn Fn(&Path) -> io::Result<Vec<u8>>,
}

impl SecretSource<'static> {
    pub const PROCESS: Self = Self {
        env_var: &process_env_var,
        read_file: &process_read_file,
    };
}

fn process_env_var(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

fn process_read_file(path: &Path) -> io::Result<Vec<u8>> {
    std::fs::read(path)
}

#[derive(Debug, thiserror::Error)]
pub enum SecretResolutionError {
    #[error("environment variable `{var}` is not set")]
    EnvVarNotSet { var: String },
    #[error("environment variable `{var}` is not valid UTF-8")]
    EnvVarNotUnicode { var: String },
    #[error("environment variable `{var}` is empty")]
    EnvVarEmpty { var: String },
    #[error("cannot read secret file `{}`", path.display())]
    FileUnreadable { path: PathBuf, source: io::Error },
    #[error("secret file `{}` is empty", path.display())]
    FileEmpty { path: PathBuf },
}

impl PartialEq for SecretResolutionError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::EnvVarNotSet { var: a }, Self::EnvVarNotSet { var: b })
            | (Self::EnvVarNotUnicode { var: a }, Self::EnvVarNotUnicode { var: b })
            | (Self::EnvVarEmpty { var: a }, Self::EnvVarEmpty { var: b }) => a == b,
            (
                Self::FileUnreadable { path: a, source: x },
                Self::FileUnreadable { path: b, source: y },
            ) => a == b && x.kind() == y.kind(),
            (Self::FileEmpty { path: a }, Self::FileEmpty { path: b }) => a == b,
            (
                Self::EnvVarNotSet { .. }
                | Self::EnvVarNotUnicode { .. }
                | Self::EnvVarEmpty { .. }
                | Self::FileUnreadable { .. }
                | Self::FileEmpty { .. },
                _,
            ) => false,
        }
    }
}

impl SecretRef {
    /// Reads the secret. Values are returned byte for byte (a trailing newline is kept); an unset or
    /// empty source is an error, never an empty secret.
    pub fn resolve(&self, source: &SecretSource<'_>) -> Result<SecretValue, SecretResolutionError> {
        match self {
            Self::Env(var) => {
                let value = (source.env_var)(var)
                    .ok_or_else(|| SecretResolutionError::EnvVarNotSet { var: var.clone() })?;
                let value = value
                    .into_string()
                    .ok()
                    .ok_or_else(|| SecretResolutionError::EnvVarNotUnicode { var: var.clone() })?;
                if value.is_empty() {
                    return Err(SecretResolutionError::EnvVarEmpty { var: var.clone() });
                }
                Ok(SecretValue(value.into_bytes().into_boxed_slice()))
            }
            Self::File(path) => {
                let contents = (source.read_file)(path).map_err(|source| {
                    SecretResolutionError::FileUnreadable {
                        path: path.clone(),
                        source,
                    }
                })?;
                if contents.is_empty() {
                    return Err(SecretResolutionError::FileEmpty { path: path.clone() });
                }
                Ok(SecretValue(contents.into_boxed_slice()))
            }
        }
    }
}

/// A resolved secret. Its `Debug` output is redacted and it cannot be serialized.
pub struct SecretValue(Box<[u8]>);

impl SecretValue {
    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    pub fn expose_str(&self) -> Result<&str, std::str::Utf8Error> {
        std::str::from_utf8(&self.0)
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(<redacted>)")
    }
}

/// Writes a secret as the key that references it (`foo_env` or `foo_file`) and never its value.
pub(crate) fn serialize_secret<M: SerializeMap>(
    map: &mut M,
    name: &str,
    secret: &SecretRef,
) -> Result<(), M::Error> {
    match secret {
        SecretRef::Env(variable) => map.serialize_entry(&format!("{name}_env"), variable),
        SecretRef::File(path) => map.serialize_entry(&format!("{name}_file"), path),
    }
}

/// [`serialize_secret`] for a secret that may be unset, which writes no key.
pub(crate) fn serialize_optional_secret<M: SerializeMap>(
    map: &mut M,
    name: &str,
    secret: Option<&SecretRef>,
) -> Result<(), M::Error> {
    secret.map_or(Ok(()), |secret| serialize_secret(map, name, secret))
}

#[cfg(test)]
#[path = "secret_test.rs"]
mod secret_test;
