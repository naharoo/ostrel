//! What a caller asks of an op: the request, the options it tightens and the values each is parsed into.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use ostrel_proto::canonical_descriptor_set::ContentHash;
use ostrel_proto::identifiers::{GroupName, OpId};
use ostrel_proto::ostrel::gateway::v1::CallHeader;
use uuid::{Builder, Uuid};

/// The names Ostrel keeps for itself, which no caller's metadata may use.
const RESERVED_NAMES: [&str; 4] = ["authorization", "traceparent", "tracestate", "baggage"];
/// The prefixes Ostrel and gRPC keep for themselves.
const RESERVED_PREFIXES: [&str; 2] = ["ostrel-", "grpc-"];

/// One request-response call a caller makes, with the options it tightens. Every value it carries was parsed
/// when it was set, so nothing is checked again on the way to the wire.
#[derive(Debug, Clone)]
pub struct Call {
    op: OpId,
    request: Option<Vec<u8>>,
    request_type: String,
    descriptor_hash: Option<ContentHash>,
    on_behalf_of: Option<UserToken>,
    timeout: Option<CallTimeout>,
    target_group: Option<GroupName>,
    metadata: BTreeMap<MetadataName, String>,
    idempotency_key: Option<String>,
    keyed_by_request: bool,
    deduplicates_on_header_key: bool,
    client_request_id: ClientRequestId,
}

impl Call {
    /// A call of `op` carrying `request`, with a client request id of its own.
    pub fn of(op: OpId, request: Vec<u8>) -> Self {
        Self {
            op,
            request: Some(request),
            request_type: String::new(),
            descriptor_hash: None,
            on_behalf_of: None,
            timeout: None,
            target_group: None,
            metadata: BTreeMap::new(),
            idempotency_key: None,
            keyed_by_request: false,
            deduplicates_on_header_key: false,
            client_request_id: ClientRequestId::generate(),
        }
    }

    /// A call of `op` that carries no payload in its header: the opening of a stream-request or a channel,
    /// whose first item the caller sends as an item unless it names one with [`Call::first_item`].
    pub fn opening(op: OpId) -> Self {
        let mut call = Self::of(op, Vec::new());
        call.request = None;
        call
    }

    /// The first item of a stream-request or a channel, carried in the call's header. An op whose call rules
    /// read the request needs it there, so that they judge the caller's real first item.
    #[must_use]
    pub fn first_item(mut self, item: Vec<u8>) -> Self {
        self.request = Some(item);
        self
    }

    pub fn op(&self) -> &OpId {
        &self.op
    }

    /// What the logs of the caller, the node and the responder name this call by.
    pub fn client_request_id(&self) -> &ClientRequestId {
        &self.client_request_id
    }

    /// The end user the call is made for.
    #[must_use]
    pub fn on_behalf_of(mut self, user: UserToken) -> Self {
        self.on_behalf_of = Some(user);
        self
    }

    /// How long the caller gives the call, which only tightens the op's own timeout.
    #[must_use]
    pub fn timeout(mut self, timeout: CallTimeout) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// The group a `TARGETED` call goes to.
    #[must_use]
    pub fn target_group(mut self, group: GroupName) -> Self {
        self.target_group = Some(group);
        self
    }

    /// The idempotency key of a call whose op takes its key from the call's header. A node ignores it on an
    /// op whose key is a request field or that has no key source, so naming a key never makes the sdk
    /// submit the call again: only the contract's marking does (`deduplicating_on_its_key`).
    #[must_use]
    pub fn idempotency_key(mut self, key: String) -> Self {
        self.idempotency_key = Some(key);
        self
    }

    /// Gives the call a random key unless the caller named one, for an op that requires a key in its header.
    /// The key is generated here, once, so every submission of this call carries the same one. Setting it
    /// marks the call as one the op deduplicates on that key, which a hand-built call asserts itself.
    #[doc(hidden)]
    #[must_use]
    pub fn generating_a_missing_key(self) -> Self {
        self.generating_a_missing_key_from(Uuid::new_v4().into_bytes())
    }

    /// `generating_a_missing_key` with the random bytes of the key given, so a test fixes the draw.
    pub(crate) fn generating_a_missing_key_from(mut self, random: [u8; 16]) -> Self {
        self.idempotency_key.get_or_insert_with(|| {
            Builder::from_random_bytes(random)
                .into_uuid()
                .as_hyphenated()
                .to_string()
        });
        self.deduplicates_on_header_key = true;
        self
    }

    /// Says the contract has the op deduplicate on the key in the call's header. It holds only together with
    /// a non-empty key, named or generated. Generated code reaches the same marking through
    /// `generating_a_missing_key`; a hand-built call that sets it asserts the contract itself.
    #[doc(hidden)]
    #[must_use]
    pub fn deduplicating_on_its_key(mut self) -> Self {
        self.deduplicates_on_header_key = true;
        self
    }

    /// Says the op reads the call's key from the request, which the stub checked is there. The sdk cannot read
    /// the key itself, and only a call that has one may be submitted again. A hand-built call that sets it
    /// asserts the contract itself.
    #[doc(hidden)]
    #[must_use]
    pub fn keyed_by_its_request(mut self) -> Self {
        self.keyed_by_request = true;
        self
    }

    /// Whether the node can tell a second submission of this call from a new one, which is the only kind of
    /// call the sdk submits again.
    pub(crate) fn is_keyed(&self) -> bool {
        self.keyed_by_request
            || (self.deduplicates_on_header_key
                && self
                    .idempotency_key
                    .as_deref()
                    .is_some_and(|key| !key.is_empty()))
    }

    /// How long the caller gave the call, if it tightened that.
    pub(crate) fn timeout_limit(&self) -> Option<Duration> {
        self.timeout
            .and_then(|timeout| Duration::try_from(timeout.into_wire()).ok())
    }

    /// Whether the caller named a key and named it empty, which no node reads as a key.
    pub(crate) fn names_an_empty_key(&self) -> bool {
        self.idempotency_key.as_deref() == Some("")
    }

    /// One custom metadata entry, which reaches the responder unchanged.
    #[must_use]
    pub fn metadata(mut self, name: MetadataName, value: String) -> Self {
        self.metadata.insert(name, value);
        self
    }

    /// The fully-qualified protobuf type of the request, which a generated stub takes from its descriptor
    /// and the node checks against the op's.
    #[must_use]
    pub fn request_type(mut self, type_name: String) -> Self {
        self.request_type = type_name;
        self
    }

    /// The contract revision the caller was generated from, which a node logs when it differs from its own.
    #[must_use]
    pub fn compiled_from(mut self, descriptor_hash: ContentHash) -> Self {
        self.descriptor_hash = Some(descriptor_hash);
        self
    }

    /// The header that opens the call's `Invoke` stream. Every option the caller left alone is left empty,
    /// which asks for the op policy's own value.
    pub(crate) fn header(self) -> CallHeader {
        CallHeader {
            op: self.op.to_string(),
            payload: self.request,
            on_behalf_of: self.on_behalf_of.map_or_default(|user| user.0),
            idempotency_key: self.idempotency_key.unwrap_or_default(),
            timeout: self.timeout.map(CallTimeout::into_wire),
            wait_for_responder: None,
            max_attempts: 0,
            target_group: self
                .target_group
                .map_or_default(|group| group.as_str().to_owned()),
            metadata: self
                .metadata
                .into_iter()
                .map(|(name, value)| (name.0, value))
                .collect(),
            trace: None,
            initial_credits: 0,
            descriptor_hash: self.descriptor_hash.map_or_default(|hash| hash.to_string()),
            client_request_id: self.client_request_id.to_string(),
            type_name: self.request_type,
            initial_credit_bytes: 0,
        }
    }
}

/// How long a caller gives a call. Positive, and short enough to travel as a protobuf duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallTimeout(prost_types::Duration);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CallTimeoutError {
    #[error("a call timeout must be longer than no time at all")]
    NotPositive,
    #[error("a call timeout must be short enough to travel as a protobuf duration")]
    NotADuration,
}

impl CallTimeout {
    pub(crate) fn into_wire(self) -> prost_types::Duration {
        self.0
    }
}

impl TryFrom<Duration> for CallTimeout {
    type Error = CallTimeoutError;

    fn try_from(timeout: Duration) -> Result<Self, Self::Error> {
        if timeout.is_zero() {
            return Err(CallTimeoutError::NotPositive);
        }
        prost_types::Duration::try_from(timeout)
            .map(Self)
            .map_err(|_too_long| CallTimeoutError::NotADuration)
    }
}

/// The raw user JWT a call is made on behalf of. Never printed, so no call formatted for a log carries it.
#[derive(Clone, PartialEq, Eq)]
pub struct UserToken(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum UserTokenError {
    #[error("a user token is empty")]
    Empty,
    #[error("a user token contains whitespace")]
    ContainsWhitespace,
}

impl FromStr for UserToken {
    type Err = UserTokenError;

    fn from_str(token: &str) -> Result<Self, Self::Err> {
        if token.is_empty() {
            return Err(UserTokenError::Empty);
        }
        if token.chars().any(char::is_whitespace) {
            return Err(UserTokenError::ContainsWhitespace);
        }
        Ok(Self(token.to_owned()))
    }
}

impl fmt::Debug for UserToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UserToken(<redacted>)")
    }
}

/// The name of one custom metadata entry of a call. Whether a node forwards it depends on its own
/// `metadata.allowed_prefixes`, which only the node knows; what is checked here is what every node refuses.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MetadataName(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MetadataNameError {
    #[error("a metadata name is empty")]
    Empty,
    #[error("a metadata name must be lowercase")]
    NotLowercase,
    #[error("a metadata name must not contain `{character}`")]
    IllegalCharacter { character: char },
    #[error("the name is one Ostrel keeps for itself and never forwards")]
    Reserved,
}

impl MetadataName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for MetadataName {
    type Err = MetadataNameError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        if name.is_empty() {
            return Err(MetadataNameError::Empty);
        }
        if name.chars().any(char::is_uppercase) {
            return Err(MetadataNameError::NotLowercase);
        }
        if let Some(character) = name
            .chars()
            .find(|character| !is_name_character(*character))
        {
            return Err(MetadataNameError::IllegalCharacter { character });
        }
        if RESERVED_NAMES.contains(&name)
            || RESERVED_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
        {
            return Err(MetadataNameError::Reserved);
        }
        Ok(Self(name.to_owned()))
    }
}

fn is_name_character(character: char) -> bool {
    character.is_ascii_lowercase()
        || character.is_ascii_digit()
        || matches!(character, '-' | '_' | '.')
}

impl fmt::Display for MetadataName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why a call should stop, as the responder, the call record and the audit log receive it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelReason(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CancelReasonError {
    #[error("a cancel reason has {characters} characters, more than {MAX_REASON_CHARACTERS}")]
    TooLong { characters: usize },
}

/// The longest cancel reason the gateway keeps, in characters.
const MAX_REASON_CHARACTERS: usize = 256;

impl CancelReason {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CancelReason {
    type Error = CancelReasonError;

    fn try_from(reason: String) -> Result<Self, Self::Error> {
        let characters = reason.chars().count();
        if characters > MAX_REASON_CHARACTERS {
            return Err(CancelReasonError::TooLong { characters });
        }
        Ok(Self(reason))
    }
}

impl fmt::Display for CancelReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What the logs of every party name one logical call by, generated per call by the sdk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientRequestId(Uuid);

impl ClientRequestId {
    fn generate() -> Self {
        Self(Uuid::now_v7())
    }
}

impl fmt::Display for ClientRequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.as_hyphenated())
    }
}

#[cfg(test)]
#[path = "call_test.rs"]
mod call_test;
