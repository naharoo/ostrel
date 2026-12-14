//! The HTTP and server-sent events listener, with JSON transcoding of gateway calls.

pub mod body;
pub mod call_document;
pub mod call_events;
pub mod call_resource;
pub mod cors;
pub mod edge;
pub mod event_link;
pub mod http_calls;
pub mod negotiation;
pub mod oauth;
pub mod prefer;
pub mod request_headers;
pub mod route;
pub mod sse;
pub mod status;

#[cfg(test)]
mod http_calls_support;
#[cfg(test)]
mod test_support;
