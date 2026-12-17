//! The machine codes a node and an SDK both put in `Outcome.detail_code` and `Failure.detail_code`.

/// A responder's response did not decode or violated the contract.
pub const INVALID_RESPONSE: &str = "INVALID_RESPONSE";

/// A responder returned an application error its op does not declare.
pub const UNDECLARED_ERROR: &str = "UNDECLARED_ERROR";

/// A call carried a user token to a listener with `accept_user_auth: false`.
pub const USER_AUTH_NOT_ACCEPTED: &str = "USER_AUTH_NOT_ACCEPTED";

/// A call's user holds an integer attribute that the `Value` of an `Invocation` cannot carry exactly.
pub const USER_ATTRIBUTE_NOT_REPRESENTABLE: &str = "USER_ATTRIBUTE_NOT_REPRESENTABLE";

/// A stream's channel holds a gap: an entry a Backend lost or trimmed, so that the stream can no longer be told whole.
pub const SEQ_GAP: &str = "SEQ_GAP";

/// The payloads of a call, or of the items of its stream, are larger than a node carries.
pub const PAYLOAD_TOO_LARGE: &str = "PAYLOAD_TOO_LARGE";

/// A call asked a listener for an exchange pattern or a dispatch it cannot carry.
pub const PATTERN_UNSUPPORTED: &str = "PATTERN_UNSUPPORTED";

/// A request body arrived in a content type the listener does not read.
pub const CONTENT_TYPE_UNSUPPORTED: &str = "CONTENT_TYPE_UNSUPPORTED";

/// A request asked for a response media type the listener cannot produce.
pub const ACCEPT_UNSUPPORTED: &str = "ACCEPT_UNSUPPORTED";

/// A request named a route with a method the route does not take.
pub const METHOD_NOT_ALLOWED: &str = "METHOD_NOT_ALLOWED";
