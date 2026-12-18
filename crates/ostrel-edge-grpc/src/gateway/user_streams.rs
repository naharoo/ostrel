//! How many long streams (`Invoke` and `Attach`) one user holds open on a listener of one node, and the stream slot
//! each of them holds.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_auth::cel::{AttributeValue, Attributes};

/// A user as its issuer vouched for it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct User {
    issuer: String,
    subject: String,
}

impl User {
    /// The user the attributes name, none where they name no subject: a caller that holds no user token has no user.
    fn of(attributes: &Attributes) -> Option<Self> {
        let subject = text(attributes, "subject");
        (!subject.is_empty()).then(|| Self {
            issuer: text(attributes, "issuer").to_owned(),
            subject: subject.to_owned(),
        })
    }
}

fn text<'a>(attributes: &'a Attributes, name: &str) -> &'a str {
    match attributes.get(name) {
        Some(AttributeValue::String(value)) => value,
        Some(AttributeValue::StringList(_) | AttributeValue::Bool(_) | AttributeValue::Int(_))
        | None => "",
    }
}

type Held = Arc<Mutex<HashMap<User, usize>>>;

/// The long streams each user holds open on one listener of one node, which are at most `cap` for one user.
#[derive(Clone)]
pub struct UserStreams {
    cap: usize,
    held: Held,
}

/// A user holds the most streams the listener allows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the user holds {cap} streams on this listener, the most it allows")]
pub struct UserStreamsFull {
    pub cap: usize,
}

/// The stream slot a user holds for one stream, which is given back when this is dropped.
#[derive(Debug)]
pub struct UserStreamSlot {
    user: User,
    held: Held,
}

impl UserStreams {
    /// Streams that let each user hold `cap`.
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            held: Held::default(),
        }
    }

    /// Streams that refuse no user.
    pub fn unbounded() -> Self {
        Self::new(usize::MAX)
    }

    /// A stream slot for the user `attributes` name, none where they name no user, or the refusal where the user holds
    /// the cap already. The count is read and raised in one step.
    pub(crate) fn open(
        &self,
        attributes: &Attributes,
    ) -> Result<Option<UserStreamSlot>, UserStreamsFull> {
        let Some(user) = User::of(attributes) else {
            return Ok(None);
        };
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let count = held.entry(user.clone()).or_default();
        if *count >= self.cap {
            if *count == 0 {
                held.remove(&user);
            }
            return Err(UserStreamsFull { cap: self.cap });
        }
        *count += 1;
        drop(held);
        Ok(Some(UserStreamSlot {
            user,
            held: Arc::clone(&self.held),
        }))
    }

    /// The most streams one user holds.
    pub fn cap(&self) -> usize {
        self.cap
    }

    /// Whether `other` counts the slots of the same listener: clones do, streams made apart do not.
    pub fn shares_slots_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.held, &other.held)
    }

    #[cfg(test)]
    fn users_holding_streams(&self) -> usize {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

impl Drop for UserStreamSlot {
    fn drop(&mut self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = held.get_mut(&self.user) {
            *count -= 1;
            if *count == 0 {
                held.remove(&self.user);
            }
        }
    }
}

#[cfg(test)]
#[path = "user_streams_test.rs"]
mod user_streams_test;
