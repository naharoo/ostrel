//! Keys, tokens, registries and fakes shared by the client auth unit tests.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ostrel_config::{
    CelExpression, ClientAuthConfig, ClientEntry, ClientMethods, ClientSecretHash,
    ClientSecretMethod, ConfigDuration, FederationEntry, PrivateKeyJwtMethod, SecretRef,
    SecretSource,
};
use ring::rand::SystemRandom;
use ring::signature::{
    ECDSA_P256_SHA256_FIXED_SIGNING, ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair,
    KeyPair, RSA_PKCS1_SHA256, RSA_PKCS1_SHA384, RSA_PKCS1_SHA512, RSA_PSS_SHA256, RSA_PSS_SHA384,
    RSA_PSS_SHA512, RsaKeyPair,
};
use serde_json::{Value, json};

use crate::client::random::{RandomSource, RandomUnavailable};
use crate::client::{ClientRegistry, FetchKeySet, JwksFetchError, RegistryFilesError};
use crate::jwt::KeySet;

pub(crate) const RSA_PKCS8: &str = "MIIEvwIBADANBgkqhkiG9w0BAQEFAASCBKkwggSlAgEAAoIBAQCuDe/DbNraQrXyjwLQex5VQtmgiN0xITWDohkFzSV8igNWbgVMO7CxOPetmzzjdBRw2tkZAEMZn8sRT0GCL8N7A6Kk9mg2IsMipZFRrJHx4418Bn+vxI4vj0dDYrKKbbJFr8JkknG017KOpDcR5FWi00Yog7AG4rUxRqu6KRXI73zRNkhdX67gdMQw2KfVveffE5y2N3VBRwnmXUxLJdfAwKIItLncnkk5fg5PmQ4kf6f8IcmK1E9bZFoJva6Fp1JlnqVaShA1RCR7idbymIZO+w4lZ4h2apuKz52Mk1LsJ9xzZ7pGT6Vw8j1pDNlUIgy3ocCm2rBAuyHkzSay7IJVAgMBAAECggEAC/uppiq4Zo5xOGHgL7pKPFR95y+FCvzeUlG2p0+YZRqbYDfy5Wy2nXzukGU/q+kx/xMSH0aFWB5IPMjYGb5wFugJKpJMWm3KQXhkqNrYsW6ZLxDDebZuk5epsFn7MMycmW+gUoxCh9DR2kA0CmdN/gfNrLxkQhUZpGrZJ9fsSAkXrBjUEWUmopZZhiDSzm7uI9QDjAbeZ6EMGXuxG3mgroyVmujjcVIIHjT1oUpPxNPc8rRISUgeyXojkiKW/ncXagBldp8HGSlNPN8TMaCifuJsJDvBW9KDIIb0ujgDLB1S/yUqueoBkJZ/KCe/14lefrpycWexXIhQiQ4GXLuMAQKBgQDs/CeTEgXaERsSLd/2F6GsD+iDFH3iFk8zBP2JCnKMz2gj+Sx3CLlNsQc7jYu5V66IhQz30SCXYUOnsShWC+BJLOsH5oXfysynzrTtT5iercuqOvgA4kDFJQVO/HUMUIVXXowEtfEgQubcYNyPOSo5Sq+7dznP8AVZTiY0VK60qQKBgQC8BSR8bjtrEOIWEdEm5COwwlZBkpvu8OZhLS/0xnImKrE4pH9GyZkZehrq6f+ndXY99TInMmqjAcqfflyLQLHSsP7+MFWRFgS9r8OpJJkW3NIrQSL0/igU3QxHO+Cxfo6ZQOCYkQIuVnAo0yTxLmrGQcV4tlDVLpKLsCb61fZ/zQKBgQCy7PrQLrZeW7Xtttc2jccSCvzJIwqcTa3EXosyEcJFED+XkYUB5oNJ5lQIoakR6eKrzpDo9ms+AEC9dqN2vAa+GPzm/SSswAhe1lGCLyuS+rMftuASgsDWWEo2xaN2BcF3IrpiwB/q9LgrQbKlLEr18K7Xwn/SwGy5baiosBsr6QKBgQCvF77lnaX5y8wvr0HuDNDr396BzC0os/BnGLSrJ07QGjvVuuLIIh9QKXT9xRIOeYW2pyugcwP5b0aphvxZtdKjma6tOofEyBN8Lj1wu6NRNi0GmO8b5b+fxkaT48AYqvnS4CcIDSpRyq9CZXbmn0pR/JgQFQBrtqZELbPvLegTFQKBgQC7NmLe/LLuIsj888XsKPA+yP2DZ32Mfur/bwK9MmBqX1Mz117nyJF/QPBU/oGJ1lbhDCi2zkM432OUj032Av3kSKXmk2+A2YzamIoROBgBPUMUnwC69TSwVjpUNtAVnF1tiOSDJnPwWiulzsMOSPTOhJM0ORXP1+l57dRBuGjoKQ==";

pub(crate) const RSA_MODULUS: &str = "rg3vw2za2kK18o8C0HseVULZoIjdMSE1g6IZBc0lfIoDVm4FTDuwsTj3rZs843QUcNrZGQBDGZ_LEU9Bgi_DewOipPZoNiLDIqWRUayR8eONfAZ_r8SOL49HQ2Kyim2yRa_CZJJxtNeyjqQ3EeRVotNGKIOwBuK1MUaruikVyO980TZIXV-u4HTEMNin1b3n3xOctjd1QUcJ5l1MSyXXwMCiCLS53J5JOX4OT5kOJH-n_CHJitRPW2RaCb2uhadSZZ6lWkoQNUQke4nW8piGTvsOJWeIdmqbis-djJNS7Cfcc2e6Rk-lcPI9aQzZVCIMt6HAptqwQLsh5M0msuyCVQ";

pub(crate) const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
pub(crate) const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
pub(crate) const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";

pub(crate) fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn unb64(text: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(text).unwrap()
}

pub(crate) fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

pub(crate) fn object(value: Value) -> serde_json::Map<String, Value> {
    let Value::Object(map) = value else {
        panic!("not an object: {value}");
    };
    map
}

/// A key that signs test tokens, with the public JWK that verifies them.
pub(crate) enum TestKey {
    Ed25519(Ed25519KeyPair),
    Es256(EcdsaKeyPair),
    Es384(EcdsaKeyPair),
    Rsa(RsaKeyPair),
}

impl TestKey {
    pub(crate) fn ed25519(seed: u8) -> Self {
        Self::Ed25519(Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap())
    }

    pub(crate) fn es256() -> Self {
        Self::Es256(
            EcdsaKeyPair::from_private_key_and_public_key(
                &ECDSA_P256_SHA256_FIXED_SIGNING,
                &unb64(P256_D),
                &[&[4u8][..], &unb64(P256_X), &unb64(P256_Y)].concat(),
                &SystemRandom::new(),
            )
            .unwrap(),
        )
    }

    pub(crate) fn es384() -> Self {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &rng).unwrap();
        Self::Es384(
            EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, pkcs8.as_ref(), &rng)
                .unwrap(),
        )
    }

    pub(crate) fn rsa() -> Self {
        Self::Rsa(RsaKeyPair::from_pkcs8(&STANDARD.decode(RSA_PKCS8).unwrap()).unwrap())
    }

    /// The public JWK, with `kid` set.
    pub(crate) fn public_jwk(&self, kid: &str) -> Value {
        match self {
            Self::Ed25519(pair) => {
                json!({"kty": "OKP", "crv": "Ed25519", "x": b64(pair.public_key().as_ref()), "kid": kid})
            }
            Self::Es256(pair) | Self::Es384(pair) => {
                let point = pair.public_key().as_ref();
                let half = (point.len() - 1) / 2;
                let crv = if half == 32 { "P-256" } else { "P-384" };
                json!({"kty": "EC", "crv": crv, "x": b64(&point[1..=half]), "y": b64(&point[half + 1..]), "kid": kid})
            }
            Self::Rsa(_) => json!({"kty": "RSA", "n": RSA_MODULUS, "e": "AQAB", "kid": kid}),
        }
    }

    /// The private signing-key JWK of an Ed25519 key made by [`TestKey::ed25519`].
    pub(crate) fn ed25519_private_jwk(seed: u8) -> Value {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        json!({"kty": "OKP", "crv": "Ed25519", "x": b64(pair.public_key().as_ref()), "d": b64(&[seed; 32])})
    }

    pub(crate) fn es256_private_jwk() -> Value {
        json!({"kty": "EC", "crv": "P-256", "x": P256_X, "y": P256_Y, "d": P256_D})
    }

    pub(crate) fn key_set(&self, kid: &str) -> KeySet {
        KeySet::from_jwks_document(
            json!({"keys": [self.public_jwk(kid)]})
                .to_string()
                .as_bytes(),
        )
        .unwrap()
    }

    /// Signs with the algorithm named in the header for RSA keys (RS256 unless another is named), the key's own otherwise.
    pub(crate) fn sign(&self, header: &Value, claims: &Value) -> String {
        let input = signing_input(header, claims);
        let rng = SystemRandom::new();
        let signature = match self {
            Self::Ed25519(pair) => pair.sign(input.as_bytes()).as_ref().to_vec(),
            Self::Es256(pair) | Self::Es384(pair) => {
                pair.sign(&rng, input.as_bytes()).unwrap().as_ref().to_vec()
            }
            Self::Rsa(pair) => {
                let padding: &'static dyn ring::signature::RsaEncoding =
                    match header["alg"].as_str() {
                        Some("RS384") => &RSA_PKCS1_SHA384,
                        Some("RS512") => &RSA_PKCS1_SHA512,
                        Some("PS256") => &RSA_PSS_SHA256,
                        Some("PS384") => &RSA_PSS_SHA384,
                        Some("PS512") => &RSA_PSS_SHA512,
                        _ => &RSA_PKCS1_SHA256,
                    };
                let mut signature = vec![0; pair.public().modulus_len()];
                pair.sign(padding, &rng, input.as_bytes(), &mut signature)
                    .unwrap();
                signature
            }
        };
        format!("{input}.{}", b64(&signature))
    }
}

pub(crate) fn signing_input(header: &Value, claims: &Value) -> String {
    format!(
        "{}.{}",
        b64(header.to_string().as_bytes()),
        b64(claims.to_string().as_bytes())
    )
}

/// A token whose signature is an HMAC-SHA256 under `secret`.
pub(crate) fn hmac_token(header: &Value, claims: &Value, secret: &[u8]) -> String {
    let input = signing_input(header, claims);
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let tag = ring::hmac::sign(&key, input.as_bytes());
    format!("{input}.{}", b64(tag.as_ref()))
}

/// A token with an empty signature, as `alg: none` produces.
pub(crate) fn unsigned_token(header: &Value, claims: &Value) -> String {
    format!("{}.", signing_input(header, claims))
}

pub(crate) fn decode_part(token: &str, index: usize) -> Value {
    let part = token.split('.').nth(index).unwrap();
    serde_json::from_slice(&unb64(part)).unwrap()
}

/// An argon2id hash with the smallest parameters, so tests stay fast.
pub(crate) fn cheap_hash(secret: &str) -> String {
    use argon2::password_hash::PasswordHasher;
    let params = argon2::Params::new(8, 1, 1, None).unwrap();
    let argon2 = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    argon2
        .hash_password_with_salt(secret.as_bytes(), b"saltsaltsaltsalt")
        .unwrap()
        .to_string()
}

pub(crate) fn client(id: &str) -> ClientEntry {
    ClientEntry {
        id: id.to_owned(),
        enabled: true,
        labels: BTreeMap::new(),
        methods: ClientMethods::default(),
    }
}

pub(crate) fn secret_client(id: &str, secret: &str) -> ClientEntry {
    let mut entry = client(id);
    entry.methods.client_secret = Some(ClientSecretMethod {
        hash: ClientSecretHash::Inline(cheap_hash(secret)),
    });
    entry
}

pub(crate) fn federated_client(id: &str, entry_name: &str) -> ClientEntry {
    let mut entry = client(id);
    entry.methods.federation = vec![entry_name.to_owned()];
    entry
}

/// A client that authenticates with the public keys of `key` inline, under the `kid` `pk-1`.
pub(crate) fn private_key_client(id: &str, key: &TestKey) -> ClientEntry {
    let mut entry = client(id);
    entry.methods.private_key_jwt = Some(PrivateKeyJwtMethod::Jwks(
        json!({"keys": [key.public_jwk("pk-1")]}),
    ));
    entry
}

/// A client that authenticates with the keys served at `jwks_uri`.
pub(crate) fn private_key_uri_client(id: &str, jwks_uri: &str) -> ClientEntry {
    let mut entry = client(id);
    entry.methods.private_key_jwt = Some(PrivateKeyJwtMethod::JwksUri(jwks_uri.to_owned()));
    entry
}

pub(crate) const K8S_ISSUER: &str = "https://kubernetes.default.svc.cluster.local";

pub(crate) fn k8s_federation_entry() -> FederationEntry {
    FederationEntry {
        name: "k8s".to_owned(),
        issuer: K8S_ISSUER.to_owned(),
        jwks_uri: Some("https://kubernetes.default.svc/openid/v1/jwks".to_owned()),
        jwks_ca_file: None,
        jwks_bearer_token_file: None,
        audience: "ostrel".to_owned(),
        condition: Some(CelExpression::new(
            "claims.sub.startsWith('system:serviceaccount:')",
        )),
        client_id: CelExpression::new("claims.sub"),
        clock_skew: ConfigDuration::from_secs(30),
    }
}

pub(crate) fn client_auth_config(clients: Vec<ClientEntry>) -> ClientAuthConfig {
    ClientAuthConfig {
        issuer: "https://ostrel.internal.acme.com".to_owned(),
        token_endpoint: None,
        audience: Some("ostrel-prod".to_owned()),
        token_ttl: ConfigDuration::from_mins(15),
        token_rate_per_second: 20,
        token_burst: 40,
        signing_keys: SecretRef::Env("OSTREL_SIGNING_KEYS".to_owned()),
        federation: vec![k8s_federation_entry()],
        clients,
        clients_files: Vec::new(),
    }
}

pub(crate) fn registry(clients: Vec<ClientEntry>) -> ClientRegistry {
    let files = FakeRegistryFiles::default();
    FakeSecrets::default()
        .as_source(|secrets| {
            ClientRegistry::load(
                &client_auth_config(clients),
                |pattern| files.expand(pattern),
                |path| files.read(path),
                secrets,
            )
        })
        .unwrap()
}

/// Client registry files in memory: glob patterns map to paths, paths to contents.
#[derive(Debug, Default)]
pub(crate) struct FakeRegistryFiles {
    pub(crate) patterns: BTreeMap<String, Vec<PathBuf>>,
    pub(crate) files: BTreeMap<PathBuf, String>,
}

impl FakeRegistryFiles {
    /// A pattern the fake does not know is an invalid pattern.
    pub(crate) fn expand(&self, pattern: &str) -> Result<Vec<PathBuf>, RegistryFilesError> {
        self.patterns
            .get(pattern)
            .cloned()
            .ok_or_else(|| RegistryFilesError::InvalidPattern {
                pattern: pattern.to_owned(),
                position: 0,
                reason: "unknown to the fake",
            })
    }

    pub(crate) fn read(&self, path: &Path) -> io::Result<String> {
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

#[derive(Debug, Default)]
pub(crate) struct FakeSecrets {
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) files: BTreeMap<PathBuf, Vec<u8>>,
}

impl FakeSecrets {
    fn env_var(&self, name: &str) -> Option<OsString> {
        self.env.get(name).map(OsString::from)
    }

    fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    /// Lends a [`SecretSource`] that reads this fake.
    pub(crate) fn as_source<R>(&self, use_source: impl FnOnce(&SecretSource<'_>) -> R) -> R {
        use_source(&SecretSource {
            env_var: &|name| self.env_var(name),
            read_file: &|path| self.read_file(path),
        })
    }
}

/// A key-set fetcher that answers from a script and counts its fetches.
#[derive(Debug, Clone, Default)]
pub(crate) struct FakeFetcher {
    script: Arc<Mutex<VecDeque<Result<KeySet, JwksFetchError>>>>,
    fetches: Arc<Mutex<usize>>,
}

impl FakeFetcher {
    pub(crate) fn answering(answers: Vec<Result<KeySet, JwksFetchError>>) -> Self {
        Self {
            script: Arc::new(Mutex::new(answers.into())),
            fetches: Arc::default(),
        }
    }

    pub(crate) fn fetches(&self) -> usize {
        *self.fetches.lock().unwrap()
    }

    /// The fetch function to hand to a key-set cache; every call takes the next scripted answer.
    pub(crate) fn fetch_key_set(&self) -> FetchKeySet {
        let fake = self.clone();
        Arc::new(move || {
            *fake.fetches.lock().unwrap() += 1;
            let answer = fake
                .script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(not_found()));
            Box::pin(async move { answer })
        })
    }
}

pub(crate) fn not_found() -> JwksFetchError {
    JwksFetchError::Status {
        url: "https://issuer.example/jwks".to_owned(),
        status: 404,
    }
}

/// A random source that fails every fill, to test what happens when the system random source is unavailable.
pub(crate) const FAILING_RANDOM: RandomSource<'static> = RandomSource {
    fill: &failing_fill,
};

fn failing_fill(_dest: &mut [u8]) -> Result<(), RandomUnavailable> {
    Err(RandomUnavailable)
}

/// What a [`HeldIssuer`] answers to a request it holds.
pub(crate) enum IssuerAnswer {
    Keys(String),
    Unavailable,
}

/// An issuer on a local listener the test holds: it reads every request, counts it, and answers only when the
/// test says so, in the order the requests arrived.
pub(crate) struct HeldIssuer {
    pub(crate) base: String,
    requests: Arc<std::sync::atomic::AtomicUsize>,
    arrivals: Arc<tokio::sync::Semaphore>,
    answers: tokio::sync::mpsc::UnboundedSender<IssuerAnswer>,
}

impl HeldIssuer {
    pub(crate) async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let arrivals = Arc::new(tokio::sync::Semaphore::new(0));
        let (answers, receiver) = tokio::sync::mpsc::unbounded_channel();
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));
        let (counted, arriving) = (Arc::clone(&requests), Arc::clone(&arrivals));
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (counted, arriving, receiver) = (
                    Arc::clone(&counted),
                    Arc::clone(&arriving),
                    Arc::clone(&receiver),
                );
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        stream.read_exact(&mut byte).await.unwrap();
                        head.push(byte[0]);
                    }
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    arriving.add_permits(1);
                    let (status, body) = match receiver.lock().await.recv().await {
                        Some(IssuerAnswer::Keys(body)) => (200, body),
                        Some(IssuerAnswer::Unavailable) | None => (503, String::new()),
                    };
                    let response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                });
            }
        });
        Self {
            base,
            requests,
            arrivals,
            answers,
        }
    }

    /// The URL of the key set, which the issuer name `base` and a `jwks_uri` of `keys_url` make a source of.
    pub(crate) fn keys_url(&self) -> String {
        format!("{}/keys", self.base)
    }

    /// Completes when one more request has reached the issuer than the calls before it consumed.
    pub(crate) async fn request_arrives(&self) {
        self.arrivals.acquire().await.unwrap().forget();
    }

    pub(crate) fn answer(&self, answer: IssuerAnswer) {
        self.answers.send(answer).unwrap();
    }

    pub(crate) fn requests(&self) -> usize {
        self.requests.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn keys_document(key: &TestKey, kid: &str) -> IssuerAnswer {
        IssuerAnswer::Keys(json!({"keys": [key.public_jwk(kid)]}).to_string())
    }
}

/// A clock the test moves: its wall time starts at `FakeTime::START` seconds after the epoch and a wait completes
/// only when the test has advanced it past the wait's instant.
#[derive(Clone)]
pub(crate) struct FakeTime {
    offset: Arc<tokio::sync::watch::Sender<Duration>>,
    requested: Arc<Mutex<Vec<Duration>>>,
    started: Arc<tokio::sync::watch::Sender<usize>>,
    /// The instants, as offsets from `START`, of the waits that are being awaited now.
    parked: Arc<tokio::sync::watch::Sender<Vec<Duration>>>,
}

/// A wait that is being awaited, until it completes or is dropped.
struct Parked {
    parked: Arc<tokio::sync::watch::Sender<Vec<Duration>>>,
    until: Duration,
}

impl Parked {
    fn new(parked: Arc<tokio::sync::watch::Sender<Vec<Duration>>>, until: Duration) -> Self {
        parked.send_modify(|waits| waits.push(until));
        Self { parked, until }
    }
}

impl Drop for Parked {
    fn drop(&mut self) {
        self.parked.send_modify(|waits| {
            if let Some(position) = waits.iter().position(|until| *until == self.until) {
                waits.remove(position);
            }
        });
    }
}

impl FakeTime {
    pub(crate) const START: u64 = 1_800_000_000;

    pub(crate) fn new() -> Self {
        Self {
            offset: Arc::new(tokio::sync::watch::channel(Duration::ZERO).0),
            requested: Arc::default(),
            started: Arc::new(tokio::sync::watch::channel(0).0),
            parked: Arc::new(tokio::sync::watch::channel(Vec::new()).0),
        }
    }

    /// The instants of the waits being awaited now, earliest first, as offsets from `START`.
    pub(crate) fn parked(&self) -> Vec<Duration> {
        let mut waits = self.parked.borrow().clone();
        waits.sort();
        waits
    }

    /// Completes once a task awaits a wait for `until`, an offset from `START`.
    pub(crate) async fn parked_until(&self, until: Duration) {
        self.parked
            .subscribe()
            .wait_for(|waits| waits.contains(&until))
            .await
            .unwrap();
    }

    /// Completes once no wait is awaited: every task that waited has completed or been dropped.
    pub(crate) async fn none_parked(&self) {
        self.parked
            .subscribe()
            .wait_for(Vec::is_empty)
            .await
            .unwrap();
    }

    pub(crate) fn wall_now(&self) -> SystemTime {
        at(Self::START) + *self.offset.borrow()
    }

    pub(crate) fn advance(&self, by: Duration) {
        self.offset.send_modify(|offset| *offset += by);
    }

    /// The durations of the waits begun so far, in the order they began.
    pub(crate) fn requested(&self) -> Vec<Duration> {
        self.requested.lock().unwrap().clone()
    }

    /// Completes once `count` waits have begun in all.
    pub(crate) async fn waits_begun(&self, count: usize) {
        self.started
            .subscribe()
            .wait_for(|begun| *begun >= count)
            .await
            .unwrap();
    }

    pub(crate) fn warmup_clock(&self) -> crate::client::WarmupClock {
        let (now, wait) = (self.clone(), self.clone());
        crate::client::WarmupClock {
            wall_now: Arc::new(move || now.wall_now()),
            wait: Arc::new(move |duration| {
                let time = wait.clone();
                let until = *time.offset.borrow() + duration;
                time.requested.lock().unwrap().push(duration);
                time.started.send_modify(|begun| *begun += 1);
                Box::pin(async move {
                    let _parked = Parked::new(Arc::clone(&time.parked), until);
                    time.offset
                        .subscribe()
                        .wait_for(|offset| *offset >= until)
                        .await
                        .unwrap();
                })
            }),
        }
    }
}
