//! A client auth with fixed keys and Clients, which the unit tests of both edges authenticate callers and answer
//! OAuth requests with. It is built only with the `test-support` feature, and in the tests of this crate.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a fixture of fixed keys and Clients that tests build, which a failing construction must fail loudly"
)]

use std::collections::BTreeMap;
use std::io;
use std::time::{Duration, SystemTime};

use crate::cel::{CelCompiler, CelLimits};
use crate::client::{
    AccessTokenSettings, AccessTokens, ClientAuth, ClientRegistry, Federation, JTI_CACHE_CAPACITY,
    JwksRefreshPolicy, PrivateKeyJwt, SigningKeySet,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ostrel_config::{
    ClientAuthConfig, ClientEntry, ClientMethods, ClientSecretHash, ClientSecretMethod,
    ConfigDuration, PrivateKeyJwtMethod, SecretRef, SecretSource,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};

pub const ISSUER: &str = "https://ostrel.internal.acme.com";
pub const NOW: u64 = 1_800_000_000;

/// The argon2id hash of `s3cr3t` with the smallest parameters, so tests stay fast.
const S3CR3T_HASH: &str =
    "$argon2id$v=19$m=8,t=1,p=1$c2FsdHNhbHRzYWx0c2FsdA$PNTacFLFmgjMvvaV17Xp6rKPr7/EbMPkJtZBCt/QVKQ";

const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";
/// The Ed25519 public key of RFC 8037, appendix A.
const ED25519_X: &str = "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo";

pub fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

fn secret_client(id: &str, enabled: bool) -> ClientEntry {
    ClientEntry {
        id: id.to_owned(),
        enabled,
        labels: BTreeMap::new(),
        methods: ClientMethods {
            client_secret: Some(ClientSecretMethod {
                hash: ClientSecretHash::Inline(S3CR3T_HASH.to_owned()),
            }),
            ..ClientMethods::default()
        },
    }
}

/// The client that authenticates with `private_key_jwt`, and the seed of its key `pk-1`.
pub const PARTNER: &str = "partner-gateway";
pub const PARTNER_SEED: u8 = 1;
pub const TOKEN_ENDPOINT: &str = "https://ostrel.internal.acme.com/oauth2/token";

fn partner_key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

fn partner_client() -> ClientEntry {
    let x = URL_SAFE_NO_PAD.encode(partner_key(PARTNER_SEED).public_key().as_ref());
    ClientEntry {
        id: PARTNER.to_owned(),
        enabled: true,
        labels: BTreeMap::new(),
        methods: ClientMethods {
            private_key_jwt: Some(PrivateKeyJwtMethod::Jwks(
                json!({"keys": [{"kty": "OKP", "crv": "Ed25519", "x": x, "kid": "pk-1"}]}),
            )),
            ..ClientMethods::default()
        },
    }
}

/// An assertion of `PARTNER` for the token endpoint, signed with the key of `seed`, valid for a minute at `NOW`.
pub fn partner_assertion(jti: &str, seed: u8) -> String {
    partner_assertion_for(TOKEN_ENDPOINT, jti, seed)
}

/// As [`partner_assertion`], addressed to `audience`.
pub fn partner_assertion_for(audience: &str, jti: &str, seed: u8) -> String {
    let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let input = format!(
        "{}.{}",
        part(json!({"alg": "EdDSA", "kid": "pk-1"})),
        part(json!({"iss": PARTNER, "sub": PARTNER, "aud": audience, "exp": NOW + 60, "jti": jti})),
    );
    let signature = partner_key(seed).sign(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
}

/// `legacy-batch` and the disabled `retired-batch`, both with the secret `s3cr3t`, and `PARTNER`.
pub fn client_auth_config() -> ClientAuthConfig {
    ClientAuthConfig {
        issuer: ISSUER.to_owned(),
        token_endpoint: None,
        audience: Some("ostrel-prod".to_owned()),
        token_ttl: ConfigDuration::from_mins(15),
        token_rate_per_second: 20,
        token_burst: 40,
        signing_keys: SecretRef::Env("OSTREL_SIGNING_KEYS".to_owned()),
        federation: Vec::new(),
        clients: vec![
            secret_client("legacy-batch", true),
            secret_client("retired-batch", false),
            partner_client(),
        ],
        clients_files: Vec::new(),
    }
}

/// The published JWKS of [`client_auth`]: the active P-256 key `sk-2` and the verify-only Ed25519 key `sk-1`.
pub fn expected_jwks() -> Value {
    json!({"keys": [
        {"kty": "EC", "crv": "P-256", "x": P256_X, "y": P256_Y, "kid": "sk-2", "use": "sig", "alg": "ES256"},
        {"kty": "OKP", "crv": "Ed25519", "x": ED25519_X, "kid": "sk-1", "use": "sig", "alg": "EdDSA"},
    ]})
}

pub fn client_auth() -> ClientAuth {
    client_auth_replaying(JTI_CACHE_CAPACITY)
}

pub fn client_auth_replaying(replay_capacity: usize) -> ClientAuth {
    let config = client_auth_config();
    let no_secrets = SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::other("no secret files in tests")),
    };
    let registry = ClientRegistry::load(
        &config,
        |_| Ok(Vec::new()),
        |_| Err(io::Error::other("no registry files in tests")),
        &no_secrets,
    )
    .unwrap();
    let keys = SigningKeySet::from_json(
        json!({"keys": [
            {"kid": "sk-2", "status": "active",
             "jwk": {"kty": "EC", "crv": "P-256", "x": P256_X, "y": P256_Y, "d": P256_D}},
            {"kid": "sk-1", "status": "verify_only",
             "jwk": {"kty": "OKP", "crv": "Ed25519", "x": ED25519_X}},
        ]})
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    let settings = AccessTokenSettings::from_config(&config, "cluster").unwrap();
    let federation = Federation::new(
        Vec::new(),
        &CelCompiler::new(
            CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
        ),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap();
    let partners = PrivateKeyJwt::new(
        config.token_endpoint(),
        config.issuer,
        &registry,
        |uri| panic!("no jwks_uri client expected, asked for {uri}"),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap();
    ClientAuth::new(registry, AccessTokens::new(settings, keys), federation)
        .with_private_key_jwt(partners.with_replay_capacity(replay_capacity))
}

#[cfg(test)]
#[path = "oauth_fixture_test.rs"]
mod oauth_fixture_test;
