/// The words a name ends in when its value is never logged: a payload, or what authenticates. A name matches
/// whole, or as its last `_`-separated words, so that `client_secret` is redacted and `payload_bytes` or
/// `idempotency_key` is not.
const NEVER_LOGGED: [&str; 9] = [
    "payload",
    "token",
    "secret",
    "password",
    "authorization",
    "bearer",
    "credentials",
    "api_key",
    "private_key",
];

/// Whether the value of a field or attribute called `name` must never reach a log line.
pub fn is_never_logged(name: &str) -> bool {
    NEVER_LOGGED.iter().any(|word| {
        name.strip_suffix(word)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('_'))
    })
}

#[cfg(test)]
#[path = "never_logged_test.rs"]
mod never_logged_test;
