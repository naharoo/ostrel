//! The HTTP and server-sent events listener, with JSON transcoding of gateway calls.

mod body;
mod call_document;
mod call_events;
mod call_resource;
pub mod cors;
pub mod edge;
mod event_link;
mod event_streams;
pub mod http_calls;
pub mod negotiation;
pub mod oauth;
mod prefer;
mod request_headers;
pub mod route;
mod sse;
mod status;

#[cfg(test)]
mod http_calls_support;
#[cfg(test)]
mod test_support;
