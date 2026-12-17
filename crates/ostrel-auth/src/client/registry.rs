use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ostrel_config::{
    ClientAuthConfig, ClientEntry, ClientSecretHash as ConfiguredHash, OPERATOR_BY_PREFIX,
    ParseError, PrivateKeyJwtMethod, SecretResolutionError, SecretSource, digest_of,
    parse_client_registry,
};

use super::registry_files::RegistryFilesError;
use super::secret::{ClientSecret, ClientSecretHash, ClientSecretHashError};
use crate::cel::ClientIdentity;
use crate::jwt::{JwkError, KeySet};

/// The Clients allowed to obtain access tokens, loaded once at startup from `auth.client.clients` and the files of
/// `auth.client.clients_files`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientRegistry {
    clients: BTreeMap<String, RegisteredClient>,
    digests: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredClient {
    id: String,
    enabled: bool,
    labels: BTreeMap<String, String>,
    federation_entries: BTreeSet<String>,
    client_secret: Option<ClientSecretHash>,
    private_key_jwt: Option<PrivateKeyJwtKeys>,
}

/// Where the public keys of a `private_key_jwt` Client come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrivateKeyJwtKeys {
    Inline(Arc<KeySet>),
    /// An https URL from the registry, fetched through a key-set cache.
    Uri(String),
}

/// What a listing shows of a registered Client: who it is and the names of the ways it may authenticate, never
/// a hash, key or any other secret of those ways.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientSummary {
    pub id: String,
    pub enabled: bool,
    pub labels: BTreeMap<String, String>,
    pub methods: Vec<ClientAuthMethod>,
}

/// A way a Client may authenticate at the token endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientAuthMethod {
    ClientSecret,
    PrivateKeyJwt,
    Federation { entry: String },
}

/// Why the client registry cannot be loaded.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum ClientRegistryError {
    #[error(transparent)]
    Files(#[from] RegistryFilesError),
    #[error("client `{client_id}` cannot be digested for the config hash: {detail}")]
    Undigestible { client_id: String, detail: String },
    #[error("cannot read client registry file `{}`: {kind}", path.display())]
    FileUnreadable { path: PathBuf, kind: io::ErrorKind },
    #[error("client registry file `{}` is not a list of clients: {source}", path.display())]
    FileInvalid { path: PathBuf, source: ParseError },
    #[error(
        "client `{client_id}` begins with `{prefix}`, which names an operator of the control plane"
    )]
    ReservedClientId {
        client_id: String,
        prefix: &'static str,
    },
    #[error(
        "client `{client_id}` in `{}` begins with `{prefix}`, which names an operator of the control plane",
        path.display()
    )]
    ReservedClientIdInFile {
        path: PathBuf,
        client_id: String,
        prefix: &'static str,
    },
    #[error("a client has an empty id")]
    EmptyClientId,
    #[error("client `{client_id}` is registered twice")]
    DuplicateClient { client_id: String },
    #[error(
        "client `{client_id}` lists federation entry `{entry}`, which `auth.client.federation` does not define"
    )]
    UnknownFederationEntry { client_id: String, entry: String },
    #[error("the jwks_uri `{jwks_uri}` of client `{client_id}` is not an https URL")]
    JwksUriNotHttps { client_id: String, jwks_uri: String },
    #[error("the inline jwks of client `{client_id}` is invalid: {source}")]
    JwksInvalid { client_id: String, source: JwkError },
    #[error("the inline jwks of client `{client_id}` has no key to verify assertions with")]
    JwksEmpty { client_id: String },
    #[error("cannot read the client secret hash of client `{client_id}`: {source}")]
    HashUnresolvable {
        client_id: String,
        source: SecretResolutionError,
    },
    #[error("the client secret hash of client `{client_id}` is invalid: {source}")]
    HashInvalid {
        client_id: String,
        source: ClientSecretHashError,
    },
}

/// Why a Client may not obtain or use a token. Every variant is `invalid_client` at the token endpoint.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClientLookupError {
    #[error("client `{client_id}` is not registered")]
    UnknownClient { client_id: String },
    #[error("client `{client_id}` is disabled")]
    ClientDisabled { client_id: String },
    #[error("client `{client_id}` may not authenticate with {method:?}")]
    MethodNotAllowed {
        client_id: String,
        method: ClientAuthMethod,
    },
    #[error("wrong client secret for client `{client_id}`")]
    SecretMismatch { client_id: String },
}

impl ClientRegistry {
    /// Loads the inline clients, then the clients of every file the `clients_files` patterns match (each file once),
    /// resolving client secret hash references through `secrets`.
    pub fn load(
        config: &ClientAuthConfig,
        expand_pattern: impl Fn(&str) -> Result<Vec<PathBuf>, RegistryFilesError>,
        read_file: impl Fn(&Path) -> io::Result<String>,
        secrets: &SecretSource<'_>,
    ) -> Result<Self, ClientRegistryError> {
        let mut entries: Vec<(Option<PathBuf>, ClientEntry)> = config
            .clients
            .iter()
            .map(|entry| (None, entry.clone()))
            .collect();
        let mut files = BTreeSet::new();
        for pattern in &config.clients_files {
            for path in expand_pattern(pattern)? {
                if files.insert(path.clone()) {
                    let from_file = read_registry_file(&path, &read_file)?;
                    entries.extend(
                        from_file
                            .into_iter()
                            .map(|entry| (Some(path.clone()), entry)),
                    );
                }
            }
        }
        let federation_entries: BTreeSet<&str> = config
            .federation
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        let mut clients = BTreeMap::new();
        let mut digests = BTreeMap::new();
        for (file, entry) in entries {
            refuse_operator_prefix(&entry.id, file)?;
            let digest = digest_of(&entry).map_err(|error| ClientRegistryError::Undigestible {
                client_id: entry.id.clone(),
                detail: error.to_string(),
            })?;
            let client = RegisteredClient::from_entry(entry, &federation_entries, secrets)?;
            if clients.contains_key(&client.id) {
                return Err(ClientRegistryError::DuplicateClient {
                    client_id: client.id,
                });
            }
            digests.insert(client.id.clone(), digest);
            clients.insert(client.id.clone(), client);
        }
        Ok(Self { clients, digests })
    }

    /// The digest of every Client's entry, by id, whichever file or the inline list it came from.
    pub fn digests(&self) -> BTreeMap<String, String> {
        self.digests.clone()
    }

    /// The summary of every Client, by id.
    pub(crate) fn summaries(&self) -> Vec<ClientSummary> {
        self.clients
            .values()
            .map(RegisteredClient::summary)
            .collect()
    }

    /// The `jwks_uri` of every Client that registered one, in the order of the Client ids, for the composition root
    /// to build the fetcher of each.
    pub fn private_key_jwks_uris(&self) -> impl Iterator<Item = &str> {
        self.private_key_clients()
            .filter_map(|(_id, keys)| match keys {
                PrivateKeyJwtKeys::Uri(uri) => Some(uri.as_str()),
                PrivateKeyJwtKeys::Inline(_) => None,
            })
    }

    /// The keys of every Client that may authenticate with `private_key_jwt`, by Client id.
    pub(crate) fn private_key_clients(&self) -> impl Iterator<Item = (&str, &PrivateKeyJwtKeys)> {
        self.clients.values().filter_map(|client| {
            client
                .private_key_jwt
                .as_ref()
                .map(|keys| (client.id.as_str(), keys))
        })
    }

    pub fn get(&self, client_id: &str) -> Option<&RegisteredClient> {
        self.clients.get(client_id)
    }

    /// The Client, if it is registered and enabled.
    pub fn enabled_client(&self, client_id: &str) -> Result<&RegisteredClient, ClientLookupError> {
        let client = self
            .get(client_id)
            .ok_or_else(|| ClientLookupError::UnknownClient {
                client_id: client_id.to_owned(),
            })?;
        if client.enabled {
            Ok(client)
        } else {
            Err(ClientLookupError::ClientDisabled {
                client_id: client_id.to_owned(),
            })
        }
    }

    /// The enabled Client whose `client_secret` method accepts `secret`.
    pub fn authenticate_with_secret(
        &self,
        client_id: &str,
        secret: &ClientSecret,
    ) -> Result<&RegisteredClient, ClientLookupError> {
        let client = self.enabled_client(client_id)?;
        let hash =
            client
                .client_secret
                .as_ref()
                .ok_or_else(|| ClientLookupError::MethodNotAllowed {
                    client_id: client_id.to_owned(),
                    method: ClientAuthMethod::ClientSecret,
                })?;
        if hash.verify(secret) {
            Ok(client)
        } else {
            Err(ClientLookupError::SecretMismatch {
                client_id: client_id.to_owned(),
            })
        }
    }

    /// The enabled Client that may authenticate with `private_key_jwt`.
    pub fn private_key_client(
        &self,
        client_id: &str,
    ) -> Result<&RegisteredClient, ClientLookupError> {
        let client = self.enabled_client(client_id)?;
        if client.private_key_jwt.is_some() {
            Ok(client)
        } else {
            Err(ClientLookupError::MethodNotAllowed {
                client_id: client_id.to_owned(),
                method: ClientAuthMethod::PrivateKeyJwt,
            })
        }
    }

    /// The enabled Client a federation entry mapped an assertion to, if it lists that entry.
    pub fn federated_client(
        &self,
        client_id: &str,
        entry: &str,
    ) -> Result<&RegisteredClient, ClientLookupError> {
        let client = self.enabled_client(client_id)?;
        if client.federation_entries.contains(entry) {
            Ok(client)
        } else {
            Err(ClientLookupError::MethodNotAllowed {
                client_id: client_id.to_owned(),
                method: ClientAuthMethod::Federation {
                    entry: entry.to_owned(),
                },
            })
        }
    }
}

fn refuse_operator_prefix(
    client_id: &str,
    file: Option<PathBuf>,
) -> Result<(), ClientRegistryError> {
    if !client_id.starts_with(OPERATOR_BY_PREFIX) {
        return Ok(());
    }
    let client_id = client_id.to_owned();
    Err(match file {
        Some(path) => ClientRegistryError::ReservedClientIdInFile {
            path,
            client_id,
            prefix: OPERATOR_BY_PREFIX,
        },
        None => ClientRegistryError::ReservedClientId {
            client_id,
            prefix: OPERATOR_BY_PREFIX,
        },
    })
}

fn read_registry_file(
    path: &Path,
    read_file: impl Fn(&Path) -> io::Result<String>,
) -> Result<Vec<ClientEntry>, ClientRegistryError> {
    let text = read_file(path).map_err(|error| ClientRegistryError::FileUnreadable {
        path: path.to_path_buf(),
        kind: error.kind(),
    })?;
    parse_client_registry(&text).map_err(|source| ClientRegistryError::FileInvalid {
        path: path.to_path_buf(),
        source,
    })
}

impl RegisteredClient {
    fn from_entry(
        entry: ClientEntry,
        federation_entries: &BTreeSet<&str>,
        secrets: &SecretSource<'_>,
    ) -> Result<Self, ClientRegistryError> {
        if entry.id.is_empty() {
            return Err(ClientRegistryError::EmptyClientId);
        }
        if let Some(unknown) = entry
            .methods
            .federation
            .iter()
            .find(|name| !federation_entries.contains(name.as_str()))
        {
            return Err(ClientRegistryError::UnknownFederationEntry {
                client_id: entry.id.clone(),
                entry: unknown.clone(),
            });
        }
        let client_secret = entry
            .methods
            .client_secret
            .as_ref()
            .map(|method| resolve_hash(&entry.id, &method.hash, secrets))
            .transpose()?;
        let private_key_jwt = entry
            .methods
            .private_key_jwt
            .as_ref()
            .map(|method| resolve_keys(&entry.id, method))
            .transpose()?;
        Ok(Self {
            id: entry.id,
            enabled: entry.enabled,
            labels: entry.labels,
            federation_entries: entry.methods.federation.into_iter().collect(),
            client_secret,
            private_key_jwt,
        })
    }

    /// The public keys the Client's `private_key_jwt` assertions are verified with, if it may use that method.
    pub fn private_key_jwt_keys(&self) -> Option<&PrivateKeyJwtKeys> {
        self.private_key_jwt.as_ref()
    }

    /// A Client nobody registered, for the auth that admits any `client_id`: enabled, with no labels and no
    /// way to authenticate.
    pub(super) fn anyone(client_id: &str) -> Self {
        Self {
            id: client_id.to_owned(),
            enabled: true,
            labels: BTreeMap::new(),
            federation_entries: BTreeSet::new(),
            client_secret: None,
            private_key_jwt: None,
        }
    }

    /// What a listing shows of this Client. Every field is named, so a field added to the Client does not
    /// compile until it is shown or deliberately left out.
    fn summary(&self) -> ClientSummary {
        let Self {
            id,
            enabled,
            labels,
            federation_entries,
            client_secret,
            private_key_jwt,
        } = self;
        let secret = client_secret
            .as_ref()
            .map(|_hash| ClientAuthMethod::ClientSecret);
        let private_key = private_key_jwt
            .as_ref()
            .map(|_keys| ClientAuthMethod::PrivateKeyJwt);
        let federated = federation_entries
            .iter()
            .map(|entry| ClientAuthMethod::Federation {
                entry: entry.clone(),
            });
        ClientSummary {
            id: id.clone(),
            enabled: *enabled,
            labels: labels.clone(),
            methods: secret
                .into_iter()
                .chain(private_key)
                .chain(federated)
                .collect(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn labels(&self) -> &BTreeMap<String, String> {
        &self.labels
    }

    /// The Client as CEL's `client` sees it, with its registry labels.
    pub fn identity(&self) -> ClientIdentity {
        ClientIdentity {
            id: self.id.clone(),
            labels: self.labels.clone(),
        }
    }
}

fn resolve_keys(
    client_id: &str,
    method: &PrivateKeyJwtMethod,
) -> Result<PrivateKeyJwtKeys, ClientRegistryError> {
    match method {
        PrivateKeyJwtMethod::JwksUri(jwks_uri) => {
            let https = reqwest::Url::parse(jwks_uri)
                .is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some());
            if https {
                Ok(PrivateKeyJwtKeys::Uri(jwks_uri.clone()))
            } else {
                Err(ClientRegistryError::JwksUriNotHttps {
                    client_id: client_id.to_owned(),
                    jwks_uri: jwks_uri.clone(),
                })
            }
        }
        PrivateKeyJwtMethod::Jwks(document) => {
            let keys =
                KeySet::from_jwks_document(document.to_string().as_bytes()).map_err(|source| {
                    ClientRegistryError::JwksInvalid {
                        client_id: client_id.to_owned(),
                        source,
                    }
                })?;
            if keys.is_empty() {
                return Err(ClientRegistryError::JwksEmpty {
                    client_id: client_id.to_owned(),
                });
            }
            Ok(PrivateKeyJwtKeys::Inline(Arc::new(keys)))
        }
    }
}

/// A referenced hash is read once; surrounding whitespace (a file's trailing newline) is not part of a PHC string.
fn resolve_hash(
    client_id: &str,
    configured: &ConfiguredHash,
    secrets: &SecretSource<'_>,
) -> Result<ClientSecretHash, ClientRegistryError> {
    let invalid = |source| ClientRegistryError::HashInvalid {
        client_id: client_id.to_owned(),
        source,
    };
    match configured {
        ConfiguredHash::Inline(text) => ClientSecretHash::parse(text).map_err(invalid),
        ConfiguredHash::Reference(reference) => {
            let resolved = reference.resolve(secrets).map_err(|source| {
                ClientRegistryError::HashUnresolvable {
                    client_id: client_id.to_owned(),
                    source,
                }
            })?;
            let text = resolved
                .expose_str()
                .map_err(|_not_utf8| invalid(ClientSecretHashError::Malformed))?;
            ClientSecretHash::parse(text.trim()).map_err(invalid)
        }
    }
}

#[cfg(test)]
#[path = "registry_test.rs"]
mod registry_test;
