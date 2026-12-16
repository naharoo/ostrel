//! A fake AWS KMS for tests: the JSON protocol of `GenerateDataKey` and `Decrypt` on a loopback port, reached
//! by the real SDK through an endpoint override. Keys are named by the id a caller sends and can be disabled;
//! requests are counted per caller, the access key id of the request's credential.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ostrel_crypto::DekPlain;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// The two operations of KMS the fake speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KmsOperation {
    GenerateDataKey,
    Decrypt,
}

impl KmsOperation {
    fn from_target(target: &str) -> Option<Self> {
        match target {
            "TrentService.GenerateDataKey" => Some(Self::GenerateDataKey),
            "TrentService.Decrypt" => Some(Self::Decrypt),
            _other => None,
        }
    }
}

struct Sealed {
    key: String,
    context: Value,
    plaintext: Vec<u8>,
}

#[derive(Default)]
struct State {
    keys: HashMap<String, bool>,
    sealed: HashMap<Vec<u8>, Sealed>,
    throttle: u32,
    hang_up: u32,
    requests: HashMap<(String, KmsOperation), u64>,
    made: u64,
}

type Shared = Arc<Mutex<State>>;

fn locked(state: &Shared) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Refusal {
    status: u16,
    kind: &'static str,
    message: &'static str,
}

const fn refuse(kind: &'static str, message: &'static str) -> Refusal {
    Refusal {
        status: 400,
        kind,
        message,
    }
}

enum Failure {
    Refused(Refusal),
    HangUp,
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// A running fake KMS. It stops when dropped.
pub struct FakeKms {
    address: SocketAddr,
    state: Shared,
    task: JoinHandle<()>,
}

impl FakeKms {
    #[expect(
        clippy::expect_used,
        reason = "a test harness that cannot bind a loopback port cannot run any scenario"
    )]
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port is free");
        let address = listener
            .local_addr()
            .expect("a bound socket has an address");
        let state = Shared::default();
        let served = Arc::clone(&state);
        let task = tokio::spawn(async move {
            while let Ok((stream, _peer)) = listener.accept().await {
                tokio::spawn(serve(stream, Arc::clone(&served)));
            }
        });
        Self {
            address,
            state,
            task,
        }
    }

    /// The URL to give the SDK as its endpoint.
    pub fn endpoint(&self) -> String {
        format!("http://{}", self.address)
    }

    /// A key a request may name, enabled.
    pub fn create_key(&self, key_id: &str) {
        locked(&self.state).keys.insert(key_id.to_owned(), true);
    }

    /// The key refuses every request that names it (`DisabledException`), as one disabled or scheduled for
    /// deletion does.
    pub fn disable_key(&self, key_id: &str) {
        locked(&self.state).keys.insert(key_id.to_owned(), false);
    }

    pub fn enable_key(&self, key_id: &str) {
        locked(&self.state).keys.insert(key_id.to_owned(), true);
    }

    /// The next `requests` requests, of either operation, are answered `ThrottlingException`.
    pub fn throttle_next(&self, requests: u32) {
        locked(&self.state).throttle = requests;
    }

    /// The next `requests` requests, of either operation, are read and their connection closed with no answer,
    /// as a network that drops them does.
    pub fn hang_up_next(&self, requests: u32) {
        locked(&self.state).hang_up = requests;
    }

    /// The requests of `operation` the caller whose credential has access key id `caller` sent, served or
    /// not. A request with no credential is counted under the empty caller.
    pub fn requests(&self, caller: &str, operation: KmsOperation) -> u64 {
        locked(&self.state)
            .requests
            .get(&(caller.to_owned(), operation))
            .copied()
            .unwrap_or(0)
    }

    /// The requests of `operation` of every caller.
    pub fn total_requests(&self, operation: KmsOperation) -> u64 {
        locked(&self.state)
            .requests
            .iter()
            .filter(|((_caller, counted), _requests)| *counted == operation)
            .map(|(_key, requests)| *requests)
            .sum()
    }
}

impl Drop for FakeKms {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Request {
    target: String,
    caller: String,
    body: Vec<u8>,
}

async fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    if reader.read_line(&mut line).await.ok()? == 0 {
        return None;
    }
    let mut target = String::new();
    let mut caller = String::new();
    let mut length = 0usize;
    loop {
        line.clear();
        reader.read_line(&mut line).await.ok()?;
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':')?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "x-amz-target" => value.clone_into(&mut target),
            "content-length" => length = value.parse().ok()?,
            "authorization" => caller = access_key_of(value),
            _other => {}
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).await.ok()?;
    Some(Request {
        target,
        caller,
        body,
    })
}

/// The access key id of a SigV4 `Authorization` header: what follows `Credential=` up to the first `/`.
fn access_key_of(authorization: &str) -> String {
    authorization
        .split_once("Credential=")
        .and_then(|(_before, rest)| rest.split_once('/'))
        .map(|(access_key, _scope)| access_key.to_owned())
        .unwrap_or_default()
}

async fn serve(stream: TcpStream, state: Shared) {
    let mut reader = BufReader::new(stream);
    while let Some(request) = read_request(&mut reader).await {
        let (status, kind, body) = match answer(&state, &request) {
            Ok(body) => (200, None, body),
            Err(Failure::HangUp) => return,
            Err(Failure::Refused(refusal)) => (
                refusal.status,
                Some(refusal.kind),
                json!({"__type": refusal.kind, "message": refusal.message}),
            ),
        };
        let payload = body.to_string();
        let error_type = kind
            .map(|kind| format!("x-amzn-ErrorType: {kind}\r\n"))
            .unwrap_or_default();
        let reply = format!(
            "HTTP/1.1 {status} FAKE\r\nContent-Type: application/x-amz-json-1.1\r\nx-amzn-RequestId: fake\r\n{error_type}Content-Length: {}\r\n\r\n{payload}",
            payload.len()
        );
        if reader.get_mut().write_all(reply.as_bytes()).await.is_err() {
            return;
        }
    }
}

fn answer(state: &Shared, request: &Request) -> Result<Value, Failure> {
    let operation = KmsOperation::from_target(&request.target).ok_or_else(|| {
        refuse(
            "UnknownOperationException",
            "the fake speaks GenerateDataKey and Decrypt",
        )
    })?;
    let mut state = locked(state);
    *state
        .requests
        .entry((request.caller.clone(), operation))
        .or_insert(0) += 1;
    if state.hang_up > 0 {
        state.hang_up -= 1;
        return Err(Failure::HangUp);
    }
    if state.throttle > 0 {
        state.throttle -= 1;
        return Err(refuse("ThrottlingException", "the fake is throttling").into());
    }
    let body: Value = serde_json::from_slice(&request.body)
        .map_err(|_malformed| refuse("ValidationException", "the body is not JSON"))?;
    Ok(match operation {
        KmsOperation::GenerateDataKey => generate_data_key(&mut state, &body)?,
        KmsOperation::Decrypt => decrypt(&state, &body)?,
    })
}

fn text<'a>(body: &'a Value, field: &str) -> Option<&'a str> {
    body.get(field).and_then(Value::as_str)
}

fn context_of(body: &Value) -> Value {
    body.get("EncryptionContext")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()))
}

fn check_enabled(state: &State, key: &str) -> Result<(), Refusal> {
    match state.keys.get(key) {
        None => Err(refuse("NotFoundException", "the key does not exist")),
        Some(false) => Err(refuse("DisabledException", "the key is disabled")),
        Some(true) => Ok(()),
    }
}

fn generate_data_key(state: &mut State, body: &Value) -> Result<Value, Refusal> {
    let key = text(body, "KeyId")
        .ok_or_else(|| refuse("ValidationException", "KeyId is required"))?
        .to_owned();
    check_enabled(state, &key)?;
    if text(body, "KeySpec") != Some("AES_256") {
        return Err(refuse("ValidationException", "the fake makes AES_256 keys"));
    }
    let plaintext = DekPlain::generate()
        .map_err(|_unavailable| refuse("KMSInternalException", "no randomness"))?
        .as_bytes()
        .to_vec();
    state.made += 1;
    let blob = format!("fake-kms-blob-{}", state.made).into_bytes();
    let reply = json!({
        "KeyId": key,
        "Plaintext": STANDARD.encode(&plaintext),
        "CiphertextBlob": STANDARD.encode(&blob),
    });
    state.sealed.insert(
        blob,
        Sealed {
            key,
            context: context_of(body),
            plaintext,
        },
    );
    Ok(reply)
}

fn decrypt(state: &State, body: &Value) -> Result<Value, Refusal> {
    let blob = text(body, "CiphertextBlob")
        .and_then(|encoded| STANDARD.decode(encoded).ok())
        .ok_or_else(|| refuse("ValidationException", "CiphertextBlob is required"))?;
    let sealed = state.sealed.get(&blob).ok_or_else(|| {
        refuse(
            "InvalidCiphertextException",
            "the blob is not from this KMS",
        )
    })?;
    check_enabled(state, &sealed.key)?;
    if sealed.context != context_of(body) {
        return Err(refuse(
            "InvalidCiphertextException",
            "the encryption context does not match",
        ));
    }
    if text(body, "KeyId").is_some_and(|named| named != sealed.key) {
        return Err(refuse(
            "IncorrectKeyException",
            "the blob was not made with this key",
        ));
    }
    Ok(json!({
        "KeyId": sealed.key,
        "Plaintext": STANDARD.encode(&sealed.plaintext),
    }))
}

#[cfg(test)]
#[path = "fake_kms_test.rs"]
mod fake_kms_test;
