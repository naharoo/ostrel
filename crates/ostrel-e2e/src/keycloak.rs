//! A real Keycloak for the scenarios that need an identity provider nobody here wrote: a container with one
//! realm imported, tokens obtained from its token endpoint by the password grant, and its admin API to rotate the
//! realm's signing keys. The scenarios that use it are opt-in (`OSTREL_E2E_KEYCLOAK=1`), as the image is large and
//! slow to start.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64URL;
use serde_json::{Value, json};
use testcontainers::core::{IntoContainerPort as _, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt as _};

use crate::wait::{GRACE, Stalled, until};

/// Keycloak 26.4, pinned by digest so that no result of these scenarios changes without a change here. The reference
/// is `IMAGE:TAG`, which is `quay.io/keycloak/keycloak@sha256:<digest>`; the digest is that of the multi-platform
/// index, so every machine runs its own build of the same release.
const IMAGE: &str = "quay.io/keycloak/keycloak@sha256";
const TAG: &str = "9409c59bdfb65dbffa20b11e6f18b8abb9281d480c7ca402f51ed3d5977e6007";

/// The variable that opts a machine into the scenarios that start a Keycloak.
pub const OPT_IN_VAR: &str = "OSTREL_E2E_KEYCLOAK";

const HTTP_PORT: u16 = 8080;
const IMPORT_PATH: &str = "/opt/keycloak/data/import/ostrel-realm.json";
const ADMIN_USER: &str = "e2e-admin";
const ADMIN_PASSWORD: &str = "e2e-admin-password";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const KEY_PROVIDER: &str = "org.keycloak.keys.KeyProvider";

/// The realm every scenario signs in to.
pub const REALM: &str = "ostrel";
/// The audience the realm's tokens carry for [`CALLER_CLIENT`], and the one the nodes require.
pub const AUDIENCE: &str = "ostrel-api";
/// A public client whose access tokens carry [`AUDIENCE`].
pub const CALLER_CLIENT: &str = "ostrel-caller";
/// The audience the tokens of [`OTHER_CLIENT`] carry, which no node requires.
pub const OTHER_AUDIENCE: &str = "another-api";
/// A public client whose access tokens carry [`OTHER_AUDIENCE`] and not [`AUDIENCE`].
pub const OTHER_CLIENT: &str = "unrelated-app";
/// The user of the realm.
pub const USER: &str = "alice";
/// The signing key the realm starts with.
pub const FIRST_KEY: &str = "signing-1";
/// The `sub` of [`USER`], which the import fixes.
pub const USER_ID: &str = "7f1d4a52-8b7e-4c6e-9a3f-0d2f5b6c1e11";
const USER_PASSWORD: &str = "alice-password";

/// Why a Keycloak could not be had or did not do what a scenario asked.
#[derive(Debug, thiserror::Error)]
pub enum KeycloakError {
    #[error("the Keycloak container did not start: {0}")]
    Container(#[from] testcontainers::TestcontainersError),
    #[error("Keycloak cannot be reached: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Keycloak refused {what} with {status}: {body}")]
    Refused {
        what: &'static str,
        status: u16,
        body: String,
    },
    #[error("Keycloak's answer to {what} lacks {missing}")]
    Incomplete {
        what: &'static str,
        missing: &'static str,
    },
    #[error("{0}")]
    Stalled(#[from] Stalled),
}

/// Whether this machine opted into the scenarios that start a Keycloak.
pub fn enabled() -> bool {
    std::env::var(OPT_IN_VAR).is_ok_and(|value| value == "1")
}

/// The realm the container imports: [`USER`] with a password, a client whose tokens carry [`AUDIENCE`], a client
/// whose tokens carry [`OTHER_AUDIENCE`] instead, and one RS256 signing key named [`FIRST_KEY`], the only RS256 key the import defines (Keycloak may add secret keys that no key set publishes).
pub fn realm_import() -> Value {
    let public_client = |client_id: &str, audience: &str| {
        json!({
            "clientId": client_id,
            "enabled": true,
            "publicClient": true,
            "directAccessGrantsEnabled": true,
            "standardFlowEnabled": false,
            "protocolMappers": [{
                "name": "audience",
                "protocol": "openid-connect",
                "protocolMapper": "oidc-audience-mapper",
                "config": {
                    "included.custom.audience": audience,
                    "access.token.claim": "true",
                    "id.token.claim": "false",
                },
            }],
        })
    };
    json!({
        "id": REALM,
        "realm": REALM,
        "enabled": true,
        "sslRequired": "none",
        "accessTokenLifespan": 3600,
        "defaultSignatureAlgorithm": "RS256",
        "clients": [
            public_client(CALLER_CLIENT, AUDIENCE),
            public_client(OTHER_CLIENT, OTHER_AUDIENCE),
        ],
        "users": [{
            "id": USER_ID,
            "username": USER,
            "enabled": true,
            "email": "alice@example.test",
            "emailVerified": true,
            "firstName": "Alice",
            "lastName": "Example",
            "requiredActions": [],
            "credentials": [{"type": "password", "value": USER_PASSWORD, "temporary": false}],
        }],
        "components": {
            KEY_PROVIDER: [signing_key(FIRST_KEY, 100)],
        },
    })
}

fn signing_key(name: &str, priority: u32) -> Value {
    json!({
        "name": name,
        "providerId": "rsa-generated",
        "subComponents": {},
        "config": {
            "priority": [priority.to_string()],
            "keySize": ["2048"],
            "algorithm": ["RS256"],
            "active": ["true"],
            "enabled": ["true"],
        },
    })
}

/// The header of a compact JWS, as its issuer wrote it.
pub fn token_header(token: &str) -> Option<Value> {
    let header = token.split('.').next()?;
    serde_json::from_slice(&BASE64URL.decode(header).ok()?).ok()
}

/// The claims of a compact JWS, as its issuer wrote them.
pub fn token_claims(token: &str) -> Option<Value> {
    let claims = token.split('.').nth(1)?;
    serde_json::from_slice(&BASE64URL.decode(claims).ok()?).ok()
}

/// A running Keycloak with the realm [`REALM`]. The container stops when this value is dropped.
pub struct Keycloak {
    _container: ContainerAsync<GenericImage>,
    client: reqwest::Client,
    base: String,
}

impl Keycloak {
    /// Starts Keycloak with the realm imported and answers once the realm's discovery document is served.
    pub async fn start() -> Result<Self, KeycloakError> {
        let container = GenericImage::new(IMAGE, TAG)
            .with_exposed_port(HTTP_PORT.tcp())
            .with_wait_for(WaitFor::message_on_stdout("Listening on:"))
            .with_container_name(crate::container_name::unique("keycloak"))
            .with_env_var("KC_BOOTSTRAP_ADMIN_USERNAME", ADMIN_USER)
            .with_env_var("KC_BOOTSTRAP_ADMIN_PASSWORD", ADMIN_PASSWORD)
            .with_copy_to(IMPORT_PATH, realm_import().to_string().into_bytes())
            .with_cmd(["start-dev", "--import-realm"])
            .with_startup_timeout(Duration::from_secs(300))
            .start()
            .await?;
        let host = container.get_host().await?;
        let port = container.get_host_port_ipv4(HTTP_PORT).await?;
        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        let keycloak = Self {
            _container: container,
            client,
            base: format!("http://{host}:{port}"),
        };
        let discovery = format!("{}/.well-known/openid-configuration", keycloak.issuer());
        until(
            "the realm's discovery document served",
            GRACE * 6,
            || async {
                keycloak
                    .client
                    .get(&discovery)
                    .send()
                    .await
                    .ok()
                    .filter(|answer| answer.status().is_success())
            },
        )
        .await?;
        Ok(keycloak)
    }

    /// The `iss` of the realm's tokens: Keycloak names the host it was reached at, which is the one the nodes reach.
    pub fn issuer(&self) -> String {
        format!("{}/realms/{REALM}", self.base)
    }

    /// Where the realm publishes its signing keys.
    pub fn jwks_uri(&self) -> String {
        format!("{}/protocol/openid-connect/certs", self.issuer())
    }

    /// An access token of [`USER`] for `client`, from the realm's token endpoint by the password grant.
    pub async fn login(&self, client: &str) -> Result<String, KeycloakError> {
        let answer = self
            .client
            .post(format!("{}/protocol/openid-connect/token", self.issuer()))
            .form(&[
                ("grant_type", "password"),
                ("client_id", client),
                ("username", USER),
                ("password", USER_PASSWORD),
            ])
            .send()
            .await?;
        let body = ok_json(answer, "the password grant").await?;
        body.get("access_token")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(KeycloakError::Incomplete {
                what: "the password grant",
                missing: "an access token",
            })
    }

    /// The `kid`s the realm publishes now, in the order it lists them.
    pub async fn published_key_ids(&self) -> Result<Vec<String>, KeycloakError> {
        let answer = self.client.get(self.jwks_uri()).send().await?;
        let body = ok_json(answer, "the key set").await?;
        Ok(body
            .get("keys")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|key| key.get("kid").and_then(Value::as_str).map(str::to_owned))
            .collect())
    }

    /// Adds an RS256 signing key named `name`: the realm signs with the key of the highest `priority`.
    pub async fn add_signing_key(&self, name: &str, priority: u32) -> Result<(), KeycloakError> {
        let mut key = signing_key(name, priority);
        if let Some(object) = key.as_object_mut() {
            let _earlier = object.remove("subComponents");
            let _earlier = object.insert("parentId".to_owned(), json!(REALM));
            let _earlier = object.insert("providerType".to_owned(), json!(KEY_PROVIDER));
        }
        let answer = self
            .client
            .post(self.admin_url("components"))
            .bearer_auth(self.admin_token().await?)
            .json(&key)
            .send()
            .await?;
        expect_success(answer, "adding a signing key").await
    }

    /// Makes the key `name` passive: the realm no longer signs with it and still publishes it.
    pub async fn retire_signing_key(&self, name: &str) -> Result<(), KeycloakError> {
        let mut key = self.component(name).await?;
        if let Some(config) = key.get_mut("config").and_then(Value::as_object_mut) {
            let _earlier = config.insert("active".to_owned(), json!(["false"]));
        }
        let id = component_id(&key)?;
        let answer = self
            .client
            .put(self.admin_url(&format!("components/{id}")))
            .bearer_auth(self.admin_token().await?)
            .json(&key)
            .send()
            .await?;
        expect_success(answer, "retiring a signing key").await
    }

    /// Deletes the key `name`: the realm stops publishing it.
    pub async fn delete_signing_key(&self, name: &str) -> Result<(), KeycloakError> {
        let id = component_id(&self.component(name).await?)?;
        let answer = self
            .client
            .delete(self.admin_url(&format!("components/{id}")))
            .bearer_auth(self.admin_token().await?)
            .send()
            .await?;
        expect_success(answer, "deleting a signing key").await
    }

    async fn component(&self, name: &str) -> Result<Value, KeycloakError> {
        let answer = self
            .client
            .get(self.admin_url("components"))
            .query(&[("name", name), ("type", KEY_PROVIDER)])
            .bearer_auth(self.admin_token().await?)
            .send()
            .await?;
        let found = ok_json(answer, "reading a signing key").await?;
        found
            .as_array()
            .and_then(|components| components.first())
            .cloned()
            .ok_or(KeycloakError::Incomplete {
                what: "reading a signing key",
                missing: "the key",
            })
    }

    fn admin_url(&self, path: &str) -> String {
        format!("{}/admin/realms/{REALM}/{path}", self.base)
    }

    async fn admin_token(&self) -> Result<String, KeycloakError> {
        let answer = self
            .client
            .post(format!(
                "{}/realms/master/protocol/openid-connect/token",
                self.base
            ))
            .form(&[
                ("grant_type", "password"),
                ("client_id", "admin-cli"),
                ("username", ADMIN_USER),
                ("password", ADMIN_PASSWORD),
            ])
            .send()
            .await?;
        let body = ok_json(answer, "the administrator's login").await?;
        body.get("access_token")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(KeycloakError::Incomplete {
                what: "the administrator's login",
                missing: "an access token",
            })
    }
}

fn component_id(component: &Value) -> Result<String, KeycloakError> {
    component
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(KeycloakError::Incomplete {
            what: "reading a signing key",
            missing: "its id",
        })
}

async fn ok_json(answer: reqwest::Response, what: &'static str) -> Result<Value, KeycloakError> {
    let status = answer.status();
    if !status.is_success() {
        return Err(KeycloakError::Refused {
            what,
            status: status.as_u16(),
            body: answer.text().await.unwrap_or_default(),
        });
    }
    Ok(answer.json().await?)
}

async fn expect_success(
    answer: reqwest::Response,
    what: &'static str,
) -> Result<(), KeycloakError> {
    let status = answer.status();
    if status.is_success() {
        return Ok(());
    }
    Err(KeycloakError::Refused {
        what,
        status: status.as_u16(),
        body: answer.text().await.unwrap_or_default(),
    })
}

#[cfg(test)]
#[path = "keycloak_test.rs"]
mod keycloak_test;
