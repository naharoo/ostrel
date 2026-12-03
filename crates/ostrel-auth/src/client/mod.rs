//! Client auth: Ostrel as the OAuth 2.0 authorization server for Clients.

mod access_token;
mod client_auth;
mod federation;
mod jwks_cache;
mod jwks_fetcher;
mod keygen;
mod registry;
mod registry_files;
mod secret;
mod signing_keys;
mod token_request;
