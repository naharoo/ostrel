//! How many event streams one party holds open on a listener of one node, and the slot each of them holds.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};

use axum::extract::ConnectInfo;
use axum::http::Extensions;
use ostrel_auth::cel::{AttributeValue, Attributes};
use ostrel_core::admission::caller::Caller;

/// Who an event stream is held for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum EventStreamParty {
    /// A user, whom its issuer vouched for.
    User { issuer: String, subject: String },
    /// A client that sent its own token and has no user.
    Client(String),
    /// A caller that identified itself by nothing, which only the address of its connection tells apart.
    Source(Option<IpAddr>),
}

impl EventStreamParty {
    /// The party of `caller`. `client_token_sent` is false for a caller the node identified without a token of
    /// its own, whose client is then one every such caller shares.
    pub(crate) fn of(caller: &Caller, client_token_sent: bool, peer: Option<IpAddr>) -> Self {
        let subject = text(&caller.user, "subject");
        if !subject.is_empty() {
            return Self::User {
                issuer: text(&caller.user, "issuer").to_owned(),
                subject: subject.to_owned(),
            };
        }
        if client_token_sent {
            return Self::Client(caller.client.id.clone());
        }
        Self::Source(peer)
    }
}

fn text<'a>(attributes: &'a Attributes, name: &str) -> &'a str {
    match attributes.get(name) {
        Some(AttributeValue::String(value)) => value,
        Some(AttributeValue::StringList(_) | AttributeValue::Bool(_) | AttributeValue::Int(_))
        | None => "",
    }
}

/// The address of the connection a request arrived on, where the node served it with that known.
pub(crate) fn peer_ip(extensions: &Extensions) -> Option<IpAddr> {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(peer)| peer.ip())
}

type Held = Arc<Mutex<HashMap<EventStreamParty, usize>>>;

/// The event streams each party holds open, which are at most `cap` for one.
#[derive(Clone)]
pub(crate) struct EventStreamSlots {
    cap: usize,
    held: Held,
}

/// An event stream a party holds open, which is given back when this is dropped.
#[derive(Debug)]
pub struct EventStreamSlot {
    party: EventStreamParty,
    held: Held,
}

impl EventStreamSlots {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            cap,
            held: Held::default(),
        }
    }

    /// A slot for `party`, or none where it holds the cap already. The count is read and raised in one step.
    pub(crate) fn open(&self, party: EventStreamParty) -> Option<EventStreamSlot> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let count = held.entry(party.clone()).or_default();
        if *count >= self.cap {
            if *count == 0 {
                held.remove(&party);
            }
            return None;
        }
        *count += 1;
        drop(held);
        Some(EventStreamSlot {
            party,
            held: Arc::clone(&self.held),
        })
    }

    #[cfg(test)]
    fn parties_holding_slots(&self) -> usize {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

impl Drop for EventStreamSlot {
    fn drop(&mut self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = held.get_mut(&self.party) {
            *count -= 1;
            if *count == 0 {
                held.remove(&self.party);
            }
        }
    }
}

#[cfg(test)]
#[path = "event_streams_test.rs"]
mod event_streams_test;
