//! The data Listeners a node of this release serves.

use ostrel_config::{ListenerConfig, ListenerKind};

/// Why a node of this release cannot serve a Listener its config describes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ListenerUnsupported {
    #[error(
        "listener `{name}`: an http listener needs the HTTP+SSE edge, which this release does not serve"
    )]
    HttpEdge { name: String },
    #[error(
        "listener `{name}`: `tls` needs a terminator this release does not have; put one in front of it"
    )]
    Tls { name: String },
}

/// The Listeners this release serves, or every one of them it cannot.
///
/// A Listener a node cannot serve is refused rather than skipped: an operator who configured a Listener and
/// got a node that quietly serves nothing on it has a cluster that looks healthy and answers nothing.
pub fn servable(
    listeners: &[ListenerConfig],
) -> Result<Vec<&ListenerConfig>, Vec<ListenerUnsupported>> {
    let unsupported: Vec<ListenerUnsupported> = listeners.iter().filter_map(unsupported).collect();
    if unsupported.is_empty() {
        Ok(listeners.iter().collect())
    } else {
        Err(unsupported)
    }
}

fn unsupported(listener: &ListenerConfig) -> Option<ListenerUnsupported> {
    if listener.tls.is_some() {
        return Some(ListenerUnsupported::Tls {
            name: listener.name.clone(),
        });
    }
    match listener.kind {
        ListenerKind::Grpc => None,
        ListenerKind::Http => Some(ListenerUnsupported::HttpEdge {
            name: listener.name.clone(),
        }),
    }
}

#[cfg(test)]
#[path = "listeners_test.rs"]
mod listeners_test;
