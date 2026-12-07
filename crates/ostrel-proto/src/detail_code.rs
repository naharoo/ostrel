//! The machine codes a node and an SDK both put in `Outcome.detail_code` and `Failure.detail_code`.

/// A responder's response did not decode or violated the contract.
pub const INVALID_RESPONSE: &str = "INVALID_RESPONSE";

/// A responder returned an application error its op does not declare.
pub const UNDECLARED_ERROR: &str = "UNDECLARED_ERROR";
