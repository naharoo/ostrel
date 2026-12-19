//! Which Listeners can serve an op: the capability matrix of the Listener kinds, and the servability of each
//! visibility label an op exposes.

use ostrel_config::{ListenerConfig, ListenerKind};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

/// A label an op exposes that no Listener can serve it on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", describe(label, *reason))]
pub struct UnservableLabel {
    pub label: String,
    pub reason: Unservable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unservable {
    NoListener,
    /// Listeners serve the label, but none of their kinds supports the op's exchange pattern with its dispatch.
    ExchangePatternUnsupported {
        exchange_pattern: ExchangePattern,
        dispatch: Dispatch,
    },
}

fn describe(label: &str, reason: Unservable) -> String {
    match reason {
        Unservable::NoListener => format!("label `{label}` is served by no listener"),
        Unservable::ExchangePatternUnsupported {
            exchange_pattern,
            dispatch,
        } => format!(
            "no listener serving label `{label}` supports {} with {} dispatch",
            exchange_pattern.as_str_name(),
            dispatch.as_str_name()
        ),
    }
}

/// Whether a Listener of `kind` can carry calls of `exchange_pattern` with `dispatch`: `grpc` carries every
/// exchange pattern with both dispatches, `http` request-response with both and request-stream unicast. Neither
/// carries an unspecified exchange pattern or dispatch.
pub fn listener_supports(
    kind: ListenerKind,
    exchange_pattern: ExchangePattern,
    dispatch: Dispatch,
) -> bool {
    let dispatch_known = match dispatch {
        Dispatch::Unicast | Dispatch::Broadcast => true,
        Dispatch::Unspecified => false,
    };
    dispatch_known
        && match (kind, exchange_pattern) {
            (
                ListenerKind::Grpc,
                ExchangePattern::RequestResponse
                | ExchangePattern::RequestStream
                | ExchangePattern::StreamRequest
                | ExchangePattern::Channel,
            )
            | (ListenerKind::Http, ExchangePattern::RequestResponse) => true,
            (ListenerKind::Http, ExchangePattern::RequestStream) => dispatch == Dispatch::Unicast,
            (_, ExchangePattern::Unspecified)
            | (ListenerKind::Http, ExchangePattern::StreamRequest | ExchangePattern::Channel) => {
                false
            }
        }
}

/// The labels of `expose`, in its order, that no Listener serving them can serve an op of `exchange_pattern`
/// and `dispatch` on.
pub fn unservable_labels(
    listeners: &[ListenerConfig],
    exchange_pattern: ExchangePattern,
    dispatch: Dispatch,
    expose: &[String],
) -> Vec<UnservableLabel> {
    expose
        .iter()
        .filter_map(|label| {
            let mut serving = listeners
                .iter()
                .filter(|listener| listener.expose.contains(label))
                .peekable();
            let reason = if serving.peek().is_none() {
                Some(Unservable::NoListener)
            } else if serving
                .any(|listener| listener_supports(listener.kind, exchange_pattern, dispatch))
            {
                None
            } else {
                Some(Unservable::ExchangePatternUnsupported {
                    exchange_pattern,
                    dispatch,
                })
            };
            reason.map(|reason| UnservableLabel {
                label: label.clone(),
                reason,
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "servability_test.rs"]
mod servability_test;
