//! Client auth: Ostrel as the OAuth 2.0 authorization server for Clients. The client registry, the signing keys,
//! federated client assertions, `client_secret` verification, and the issuance and validation of access tokens.

mod access_token;
mod client_auth;
mod federation;
mod jti_cache;
mod jwks_cache;
mod jwks_fetcher;
mod jwks_warmup;
mod keygen;
mod metadata;
mod private_key_jwt;
pub(crate) mod random;
mod rate_limit;
mod registry;
mod registry_files;
mod secret;
mod signing_keys;
mod token_endpoint_limits;
mod token_request;
mod trusted_proxies;

pub use access_token::{
    AccessToken, AccessTokenError, AccessTokenSettings, AccessTokenSettingsError, AccessTokens,
    AuthenticatedClient, IssueError, IssuedAccessToken,
};
pub use client_auth::{ClientAuth, TokenEndpointError};
pub use federation::{ClientAssertion, Federation, FederationError, FederationSetupError};
pub use jti_cache::{JTI_CACHE_CAPACITY, JtiCache, JtiRefusal};
pub use jwks_cache::{
    BackgroundRefresh, FetchKeySet, JwksCache, JwksCacheError, JwksRefreshPolicy,
    JwksRefreshPolicyError, KeySetFetch,
};
pub use jwks_fetcher::{HttpJwksFetcher, JwksFetchError, JwksFetcherBuildError, JwksSource};
pub use jwks_warmup::{
    FIRST_WARMUP_WAIT, JwksWarmup, MAX_WARMUP_WAIT, RunningWarmup, Wait, WarmupClock,
};
pub use keygen::{GeneratedSigningKey, KeygenError, generate_signing_key};
pub use metadata::{
    AUTHORIZATION_SERVER_METADATA_PATH, AuthorizationServerMetadata, JWKS_PATH,
    OPENID_CONFIGURATION_PATH, TOKEN_ENDPOINT_PATH, token_endpoint_url_of_listener,
};
pub use private_key_jwt::{PrivateKeyJwt, PrivateKeyJwtError, VerifiedAssertion};
pub use rate_limit::{RateLimit, RateLimited, TokenLimitsRefused};
pub use registry::{
    ClientAuthMethod, ClientLookupError, ClientRegistry, ClientRegistryError, ClientSummary,
    PrivateKeyJwtKeys, RegisteredClient,
};
pub use registry_files::{RegistryFilesError, expand_clients_files, read_clients_file};
pub use secret::{ClientSecret, ClientSecretHash, ClientSecretHashError, hash_client_secret};
pub use signing_keys::{
    SigningError, SigningKeySet, SigningKeyStatus, SigningKeysError, TokenSigningAlgorithm,
};
pub use token_endpoint_limits::{ThrottleObserver, Throttled, TokenEndpointLimits};
pub use token_request::{
    BasicCredentials, ClientAuthentication, OAuthError, TokenRequest, TokenRequestError,
};
pub use trusted_proxies::TrustedProxies;
