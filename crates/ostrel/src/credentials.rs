//! The logins `ostrel ctl login` leaves on disk: one access token per control plane, in a file only its
//! owner can read.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::token::Token;

const CONFIG_HOME_VAR: &str = "XDG_CONFIG_HOME";
const HOME_VAR: &str = "HOME";
const FILE_LIMIT: u64 = 1 << 20;

/// What the credentials file and its directory need of the platform: privacy from the first byte, and a way
/// to see that others can enter. Where files have no owner and mode (anything but unix) nothing is private
/// and nothing is seen to be exposed, so the file is only as private as the account's own directory.
#[cfg(unix)]
mod private {
    use std::os::unix::fs::{
        DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
    };
    use std::path::Path;

    pub(super) fn create_directory(directory: &Path) -> std::io::Result<()> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)
    }

    pub(super) fn create_file(path: &Path) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    }

    /// The mode of `metadata` when others can enter or read.
    pub(super) fn exposed(metadata: &std::fs::Metadata) -> Option<u32> {
        let mode = metadata.permissions().mode() & 0o777;
        (mode & 0o077 != 0).then_some(mode)
    }

    pub(super) fn owner(metadata: &std::fs::Metadata) -> u32 {
        metadata.uid()
    }
}

#[cfg(not(unix))]
mod private {
    use std::path::Path;

    pub(super) fn create_directory(directory: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(directory)
    }

    pub(super) fn create_file(path: &Path) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
    }

    pub(super) fn exposed(_metadata: &std::fs::Metadata) -> Option<u32> {
        None
    }

    pub(super) fn owner(_metadata: &std::fs::Metadata) -> u32 {
        0
    }
}

/// A refresh token. It prints as nothing, so that no error, log line or `Debug` of what holds it can leak it.
#[derive(Clone, PartialEq, Eq)]
pub struct RefreshToken(String);

impl RefreshToken {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// The text a token request presents; the only place it leaves the type.
    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for RefreshToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RefreshToken(<redacted>)")
    }
}

/// How many seconds before the second it names a login counts as expired: a token with a second left is
/// refused by the node it reaches.
const EXPIRY_MARGIN_SECONDS: i64 = 30;

/// What a login left for one control plane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    pub access: Token,
    /// The second, counted from the Unix epoch, from which the access token is no longer valid; none when the
    /// issuer named no lifetime.
    pub expires_at_unix: Option<i64>,
    /// The issuer that issued the login: a refresh token goes to it and to no other.
    pub issuer: String,
    pub refresh: Option<RefreshToken>,
}

impl Credential {
    /// Whether the access token is no longer to be presented at `now_unix`; a login that names no expiry
    /// never is.
    pub fn is_expired(&self, now_unix: i64) -> bool {
        self.expires_at_unix
            .is_some_and(|at| at <= now_unix.saturating_add(EXPIRY_MARGIN_SECONDS))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    #[error("no place for the credentials: set `{CONFIG_HOME_VAR}` or `{HOME_VAR}`")]
    NoHome,
    #[error(
        "the credentials file `{}` is accessible to others (mode {mode:04o}): run `chmod 600 {}`",
        path.display(),
        path.display()
    )]
    TooWide { path: PathBuf, mode: u32 },
    #[error(
        "the credentials file `{}` is not in the format `ostrel ctl login` writes (line {line}, column {column}): remove it and log in again",
        path.display()
    )]
    Malformed {
        path: PathBuf,
        line: usize,
        column: usize,
    },
    #[error(
        "the credentials directory `{}` is accessible to others (mode {mode:04o}): run `chmod 700 {}`",
        path.display(),
        path.display()
    )]
    DirectoryTooWide { path: PathBuf, mode: u32 },
    #[error(
        "the credentials directory `{}` is not owned by you: refusing to keep logins in it",
        path.display()
    )]
    DirectoryNotOwned { path: PathBuf },
    #[error("the credentials file `{}` cannot be {action}: {cause}", path.display())]
    Io {
        path: PathBuf,
        action: &'static str,
        cause: std::io::Error,
    },
    #[error("the login to `{server}` has expired: run `ostrel ctl login`")]
    Expired { server: String },
}

/// The one name a control plane has in the file: scheme and host in lower case, the default port of the
/// scheme dropped, no trailing slash. Every store, lookup and removal goes through it.
fn entry_name(server: &str) -> String {
    match reqwest::Url::parse(server) {
        Ok(url) if url.has_host() => {
            let authority = url.port().map_or_else(
                || url.host_str().unwrap_or_default().to_owned(),
                |port| format!("{}:{port}", url.host_str().unwrap_or_default()),
            );
            format!(
                "{}://{authority}{}",
                url.scheme(),
                url.path().trim_end_matches('/')
            )
        }
        _ => server.trim_end_matches('/').to_owned(),
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Document {
    servers: BTreeMap<String, Stored>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at_unix: Option<i64>,
    issuer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
}

impl From<&Credential> for Stored {
    fn from(credential: &Credential) -> Self {
        Self {
            access_token: credential.access.bearer().to_owned(),
            expires_at_unix: credential.expires_at_unix,
            issuer: credential.issuer.clone(),
            refresh_token: credential.refresh.as_ref().map(|r| r.secret().to_owned()),
        }
    }
}

impl From<Stored> for Credential {
    fn from(stored: Stored) -> Self {
        Self {
            access: Token::new(stored.access_token),
            expires_at_unix: stored.expires_at_unix,
            issuer: stored.issuer,
            refresh: stored.refresh_token.map(RefreshToken::new),
        }
    }
}

/// The credentials file. Every change is read-modify-write of the whole file, so two logins at the same
/// moment may lose one: the last to finish wins.
#[derive(Debug, Clone)]
pub struct CredentialStore {
    path: PathBuf,
    directory_owner: fn(&std::fs::Metadata) -> u32,
}

impl CredentialStore {
    pub fn at(path: PathBuf) -> Self {
        Self {
            path,
            directory_owner: private::owner,
        }
    }

    /// Reads the owner of the directory through `owner`, so that a test can name a foreign one.
    #[cfg(test)]
    #[must_use]
    pub fn with_directory_owner(mut self, owner: fn(&std::fs::Metadata) -> u32) -> Self {
        self.directory_owner = owner;
        self
    }

    /// The file under `XDG_CONFIG_HOME`, or else under `.config` of the home directory.
    ///
    /// # Errors
    ///
    /// [`CredentialError::NoHome`] when neither variable is set to something.
    pub fn in_environment(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Self, CredentialError> {
        let named = |name: &str| env(name).filter(|value| !value.is_empty());
        let base = named(CONFIG_HOME_VAR)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| named(HOME_VAR).map(|home| PathBuf::from(home).join(".config")))
            .ok_or(CredentialError::NoHome)?;
        Ok(Self::at(base.join("ostrel").join("credentials.json")))
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The login to `server`, if there is one.
    ///
    /// # Errors
    ///
    /// The file cannot be read, is accessible to others, or is not in the format.
    pub fn find(&self, server: &str) -> Result<Option<Credential>, CredentialError> {
        Ok(self
            .load()?
            .servers
            .remove(&entry_name(server))
            .map(Credential::from))
    }

    /// Records the login to `server`, replacing the one it had.
    ///
    /// # Errors
    ///
    /// The file cannot be read or is refused as by [`Self::find`], or cannot be written.
    pub fn put(&self, server: &str, credential: &Credential) -> Result<(), CredentialError> {
        let mut document = self.load()?;
        document
            .servers
            .insert(entry_name(server), Stored::from(credential));
        self.store(&document)
    }

    /// Forgets the login to `server`, and the file with it when it was the last. Nothing to forget is not
    /// an error.
    ///
    /// # Errors
    ///
    /// The file cannot be read or is refused as by [`Self::find`], or cannot be written or removed.
    pub fn forget(&self, server: &str) -> Result<(), CredentialError> {
        let mut document = self.load()?;
        if document.servers.remove(&entry_name(server)).is_none() {
            return Ok(());
        }
        if document.servers.is_empty() {
            return std::fs::remove_file(&self.path).map_err(|cause| self.io("removed", cause));
        }
        self.store(&document)
    }

    fn io(&self, action: &'static str, cause: std::io::Error) -> CredentialError {
        CredentialError::Io {
            path: self.path.clone(),
            action,
            cause,
        }
    }

    fn load(&self) -> Result<Document, CredentialError> {
        self.check_directory()?;
        let file = match std::fs::File::open(&self.path) {
            Ok(file) => file,
            Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Document::default());
            }
            Err(cause) => return Err(self.io("read", cause)),
        };
        let metadata = file.metadata().map_err(|cause| self.io("read", cause))?;
        if let Some(mode) = private::exposed(&metadata) {
            return Err(CredentialError::TooWide {
                path: self.path.clone(),
                mode,
            });
        }
        serde_json::from_reader(std::io::BufReader::new(file.take(FILE_LIMIT))).map_err(|refused| {
            CredentialError::Malformed {
                path: self.path.clone(),
                line: refused.line(),
                column: refused.column(),
            }
        })
    }

    /// Writes a new file beside the old one and renames it over, so the file is never seen half written.
    fn store(&self, document: &Document) -> Result<(), CredentialError> {
        let staged = self.stage(document)?;
        std::fs::rename(&staged, &self.path).map_err(|cause| {
            Self::discard(&staged);
            self.io("written", cause)
        })
    }

    fn directory(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// An existing directory that others can enter is refused, as the file is.
    fn check_directory(&self) -> Result<(), CredentialError> {
        let directory = self.directory();
        match std::fs::metadata(directory) {
            Ok(metadata) => match private::exposed(&metadata) {
                Some(mode) => Err(CredentialError::DirectoryTooWide {
                    path: directory.to_owned(),
                    mode,
                }),
                None => Ok(()),
            },
            Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(cause) => Err(self.io("read", cause)),
        }
    }

    fn discard(staged: &Path) {
        if std::fs::remove_file(staged).is_err() {
            tracing::warn!("a half-written credentials file could not be removed");
        }
    }

    /// Writes `document` whole to a new file beside the credentials file, private from the first byte.
    fn stage(&self, document: &Document) -> Result<PathBuf, CredentialError> {
        let directory = self.directory();
        private::create_directory(directory).map_err(|cause| self.io("written", cause))?;
        self.check_directory()?;
        let staged = directory.join(format!(
            ".credentials.{}.tmp",
            uuid::Uuid::new_v4().simple()
        ));
        let written = private::create_file(&staged).and_then(|mut file| {
            serde_json::to_writer(&mut file, document).map_err(std::io::Error::from)?;
            file.flush()?;
            file.sync_all()?;
            let ours = file.metadata()?;
            let directory_metadata = std::fs::metadata(directory)?;
            Ok(private::owner(&ours) == (self.directory_owner)(&directory_metadata))
        });
        match written {
            Ok(true) => Ok(staged),
            Ok(false) => {
                Self::discard(&staged);
                Err(CredentialError::DirectoryNotOwned {
                    path: directory.to_owned(),
                })
            }
            Err(cause) => {
                Self::discard(&staged);
                Err(self.io("written", cause))
            }
        }
    }
}

#[cfg(test)]
#[path = "credentials_test.rs"]
mod credentials_test;
