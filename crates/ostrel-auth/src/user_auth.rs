//! How a node reads the user token of a call: verified by the issuers of `auth.user`, or, on a dev node only, by
//! its claims alone.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::cel::{AttributeValue, Attributes};
use crate::client::{JwksCache, JwksCacheError};
use crate::jwt::UnverifiedJws;
use crate::token_issuers::{BearerToken, IssuedTokenError, TokenIssuers};
#[cfg(doc)]
use crate::untrusted::Untrusted;

/// The attribute a dev node maps the claim `sub` to.
const SUBJECT_ATTRIBUTE: &str = "subject";

/// The attribute a dev node gives every user it reads, for the issuer the default dedup scope names.
const ISSUER_ATTRIBUTE: &str = "issuer";

/// The issuer of every user a dev node reads from an unverified token. No token issuer is configured on a dev
/// node, so no real issuer can share it, and a scope it forms is never one a verified user's can be.
pub const UNVERIFIED_ISSUER: &str = "ostrel:unverified-claims";

/// How often the line that says why user tokens were refused is written for one kind of refusal: a caller that
/// sends refused tokens as fast as it can does not set the log rate, and the line says how many it left unsaid.
pub const REFUSAL_LOG_INTERVAL: Duration = Duration::from_secs(10);

/// A reading of a monotonic clock, as the time since an origin the clock chooses.
pub type MonotonicNow = Arc<dyn Fn() -> Duration + Send + Sync>;

/// When the refusal of a user token may be said again, on a clock the node chooses.
pub struct RefusalLog {
    silent: bool,
    interval: Duration,
    now: MonotonicNow,
    said: Mutex<SaidByKind>,
}

/// What each kind of refusal has said: a token that is refused, and the keys of each issuer being unavailable,
/// which an operator reads as that issuer's outage and so is said for each issuer on its own.
#[derive(Default)]
struct SaidByKind {
    token: Said,
    keys_unavailable: HashMap<String, Said>,
}

/// The kind of a refusal, which decides what it shares a line with.
enum Refusal<'a> {
    Token,
    KeysUnavailable { issuer: &'a str },
}

/// What one kind of refusal has said.
#[derive(Clone, Copy, Default)]
struct Said {
    at: Option<Duration>,
    unsaid: u64,
}

impl RefusalLog {
    /// A log that says each kind of refusal at most once in `interval` of `now`.
    pub fn new(interval: Duration, now: MonotonicNow) -> Self {
        Self {
            silent: false,
            interval,
            now,
            said: Mutex::new(SaidByKind::default()),
        }
    }

    /// A log that never says a refusal and counts none.
    fn silent() -> Self {
        Self {
            silent: true,
            ..Self::on_the_process_clock()
        }
    }

    /// A log on the process's own monotonic clock, for a node whose clock the caller does not hand over.
    fn on_the_process_clock() -> Self {
        let origin = Instant::now();
        Self::new(REFUSAL_LOG_INTERVAL, Arc::new(move || origin.elapsed()))
    }

    /// How many refusals of the kind were not said since it last was, once it may be said now; none otherwise.
    fn due(&self, refusal: &Refusal<'_>) -> Option<u64> {
        if self.silent {
            return None;
        }
        let now = (self.now)();
        let mut said = self
            .said
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let slot = match refusal {
            Refusal::Token => &mut said.token,
            Refusal::KeysUnavailable { issuer } => said
                .keys_unavailable
                .entry((*issuer).to_owned())
                .or_default(),
        };
        let lately = slot
            .at
            .is_some_and(|at| now.saturating_sub(at) < self.interval);
        if lately {
            slot.unsaid = slot.unsaid.saturating_add(1);
            return None;
        }
        let unsaid = slot.unsaid;
        *slot = Said {
            at: Some(now),
            unsaid: 0,
        };
        Some(unsaid)
    }
}

/// How the user tokens of a node's calls are turned into the attributes of the user.
pub struct UserAuth {
    reading: Reading,
    refusals: RefusalLog,
}

enum Reading {
    /// The signature, the issuer, the audience and the time claims are verified, and the issuer's mappings apply.
    Verified(Arc<TokenIssuers>),
    /// Nothing is verified; see [`UserAuth::unverified_claims`].
    UnverifiedClaims(Arc<TokenIssuers>),
}

impl UserAuth {
    /// The user auth of a node that verifies every token with `issuers`, the issuers of its `auth.user`; a node
    /// that has none trusts no issuer, so every user token is refused.
    pub fn verified(issuers: Option<TokenIssuers>) -> Self {
        Self::reading(Reading::Verified(Arc::new(
            issuers.unwrap_or_else(TokenIssuers::none),
        )))
    }

    fn reading(reading: Reading) -> Self {
        Self {
            reading,
            refusals: RefusalLog::on_the_process_clock(),
        }
    }

    /// The same auth, saying why it refused tokens as `refusals` allows.
    #[must_use]
    pub fn logging_refusals_by(self, refusals: RefusalLog) -> Self {
        Self { refusals, ..self }
    }

    /// An auth that reads tokens as this one does, with the same issuers and the same key caches, and says
    /// nothing of the tokens it refuses.
    #[must_use]
    pub fn saying_nothing(&self) -> Self {
        Self {
            reading: match &self.reading {
                Reading::Verified(issuers) => Reading::Verified(Arc::clone(issuers)),
                Reading::UnverifiedClaims(configured) => {
                    Reading::UnverifiedClaims(Arc::clone(configured))
                }
            },
            refusals: RefusalLog::silent(),
        }
    }

    /// The user auth of a dev node: a token is parsed and its claims are used as they are. The mapping of the
    /// `configured` issuer the token's `iss` names applies to them; a token that names none gets the fixed
    /// mapping of `subject` from `sub`, [`UNVERIFIED_ISSUER`] as `issuer` and no other attribute. Nothing about
    /// the token is verified, and no key of an issuer is fetched. Only the dev composition path names this.
    pub fn unverified_claims(configured: Option<TokenIssuers>) -> Self {
        Self::reading(Reading::UnverifiedClaims(Arc::new(
            configured.unwrap_or_else(TokenIssuers::none),
        )))
    }

    /// The attributes of the user `token` names, or why it is refused.
    pub async fn attributes(
        &self,
        token: &BearerToken,
        now: SystemTime,
    ) -> Result<Attributes, IssuedTokenError> {
        match &self.reading {
            Reading::Verified(issuers) => issuers
                .verify(token, now)
                .await
                .inspect_err(|error| log_refusal(issuers, token, error, &self.refusals)),
            Reading::UnverifiedClaims(configured) => {
                let jws = UnverifiedJws::parse(token.expose())?;
                if let Some(mapped) =
                    configured.attributes_as_claimed(jws.claims_without_verification())
                {
                    return mapped;
                }
                let mut attributes = Attributes::default();
                if let Some(subject) = jws
                    .claims_without_verification()
                    .get("sub")
                    .and_then(serde_json::Value::as_str)
                {
                    attributes.insert(
                        SUBJECT_ATTRIBUTE.to_owned(),
                        AttributeValue::String(subject.to_owned()),
                    );
                    attributes.insert(
                        ISSUER_ATTRIBUTE.to_owned(),
                        AttributeValue::String(UNVERIFIED_ISSUER.to_owned()),
                    );
                }
                Ok(attributes)
            }
        }
    }

    /// The key-set caches to warm, named by their issuer; none where nothing is verified.
    pub fn warmup_targets(&self) -> Vec<(String, Arc<JwksCache>)> {
        match &self.reading {
            Reading::Verified(issuers) => issuers.warmup_targets(),
            Reading::UnverifiedClaims(_configured) => Vec::new(),
        }
    }
}

/// Says at the node why a user token was refused, at most once in [`REFUSAL_LOG_INTERVAL`] for each kind of
/// refusal (and, for unavailable keys, each issuer), with how many it left unsaid: the cause, and the configured issuer the token names where the node
/// trusts it. The cause may quote a value the token chose (its `iss`, its `alg`, its `kid`), shown by
/// [`Untrusted`] escaped and cut; nothing else of the token is logged. The caller is told none of it.
fn log_refusal(
    issuers: &TokenIssuers,
    token: &BearerToken,
    error: &IssuedTokenError,
    refusals: &RefusalLog,
) {
    let keys_unavailable = matches!(
        error,
        IssuedTokenError::Keys(JwksCacheError::Fetch(_) | JwksCacheError::KeysUnavailable)
    );
    let issuer = issuers.trusted_issuer_of(token).unwrap_or("none trusted");
    let refusal = if keys_unavailable {
        Refusal::KeysUnavailable { issuer }
    } else {
        Refusal::Token
    };
    let Some(refusals_not_said) = refusals.due(&refusal) else {
        return;
    };
    if keys_unavailable {
        tracing::warn!(%issuer, reason = %error, refusals_not_said, "the user token was refused: the keys of its issuer are unavailable");
    } else {
        tracing::info!(%issuer, reason = %error, refusals_not_said, "the user token was refused");
    }
}

#[cfg(test)]
#[path = "user_auth_test.rs"]
mod user_auth_test;
