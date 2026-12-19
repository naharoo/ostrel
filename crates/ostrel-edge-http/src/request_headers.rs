//! The headers of a call request, read into what the admission takes.

use std::collections::BTreeMap;

use axum::http::{HeaderMap, HeaderName, HeaderValue};
use ostrel_config::parse_duration;
use ostrel_core::admission::authentication::bearer_of;
use ostrel_core::admission::caller_options::CallOptions;
use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;

const TIMEOUT: HeaderName = HeaderName::from_static("ostrel-timeout");
const WAIT_FOR_RESPONDER: HeaderName = HeaderName::from_static("ostrel-wait-for-responder");
const MAX_ATTEMPTS: HeaderName = HeaderName::from_static("ostrel-max-attempts");
const TARGET_GROUP: HeaderName = HeaderName::from_static("ostrel-target-group");
const ON_BEHALF_OF: HeaderName = HeaderName::from_static("ostrel-on-behalf-of");
const IDEMPOTENCY_KEY: HeaderName = HeaderName::from_static("idempotency-key");
const TRACEPARENT: HeaderName = HeaderName::from_static("traceparent");
const TRACESTATE: HeaderName = HeaderName::from_static("tracestate");
const BAGGAGE: HeaderName = HeaderName::from_static("baggage");

/// What the headers of a call request ask for.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CallHeaders {
    pub(crate) options: CallOptions,
    pub(crate) metadata: BTreeMap<String, String>,
    pub(crate) trace: TraceContext,
}

/// A header the request got wrong, and what is wrong with it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct HeaderRefusal(pub String);

/// The user token the `Ostrel-On-Behalf-Of` header carries, if the request has the header.
pub(crate) fn on_behalf_of(headers: &HeaderMap) -> Result<Option<String>, HeaderRefusal> {
    let Some(value) = single(headers, &ON_BEHALF_OF)? else {
        return Ok(None);
    };
    bearer_of(&value)
        .map(|token| Some(token.to_owned()))
        .ok_or_else(|| HeaderRefusal("Ostrel-On-Behalf-Of is not a bearer token".to_owned()))
}

/// The call options, the custom metadata (the headers that start with an allowed prefix) and the trace context
/// the headers of a request carry.
pub(crate) fn call_headers(
    headers: &HeaderMap,
    allowed_prefixes: &[String],
) -> Result<CallHeaders, HeaderRefusal> {
    Ok(CallHeaders {
        options: CallOptions {
            timeout: duration(headers, &TIMEOUT)?,
            wait_for_responder: duration(headers, &WAIT_FOR_RESPONDER)?,
            max_attempts: max_attempts(headers)?,
            target_group: single(headers, &TARGET_GROUP)?.filter(|group| !group.is_empty()),
            idempotency_key: single(headers, &IDEMPOTENCY_KEY)?.filter(|key| !key.is_empty()),
            ..CallOptions::default()
        },
        metadata: metadata(headers, allowed_prefixes)?,
        trace: TraceContext {
            traceparent: single(headers, &TRACEPARENT)?.unwrap_or_default(),
            tracestate: single(headers, &TRACESTATE)?.unwrap_or_default(),
            baggage: single(headers, &BAGGAGE)?.unwrap_or_default(),
        },
    })
}

/// The one value of a header that a call takes once, or none where the request has no such header. Every such
/// header the edge reads is read through this function, so that none takes the first of two values.
pub(crate) fn once<'a>(
    headers: &'a HeaderMap,
    name: &HeaderName,
) -> Result<Option<&'a HeaderValue>, HeaderRefusal> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(HeaderRefusal(format!("{name} is sent more than once")));
    }
    Ok(Some(first))
}

fn single(headers: &HeaderMap, name: &HeaderName) -> Result<Option<String>, HeaderRefusal> {
    let Some(first) = once(headers, name)? else {
        return Ok(None);
    };
    first
        .to_str()
        .map(|value| Some(value.trim().to_owned()))
        .map_err(|_not_text| HeaderRefusal(format!("{name} is not text")))
}

fn duration(
    headers: &HeaderMap,
    name: &HeaderName,
) -> Result<Option<prost_types::Duration>, HeaderRefusal> {
    let Some(text) = single(headers, name)? else {
        return Ok(None);
    };
    let parsed = parse_duration(&text)
        .map_err(|error| HeaderRefusal(format!("{name} is not a duration: {error}")))?;
    let parsed = std::time::Duration::from(parsed);
    Ok(Some(prost_types::Duration {
        seconds: i64::try_from(parsed.as_secs()).unwrap_or(i64::MAX),
        nanos: i32::try_from(parsed.subsec_nanos()).unwrap_or(0),
    }))
}

fn max_attempts(headers: &HeaderMap) -> Result<Option<u32>, HeaderRefusal> {
    let Some(text) = single(headers, &MAX_ATTEMPTS)? else {
        return Ok(None);
    };
    text.parse::<u32>()
        .map(Some)
        .map_err(|_not_a_count| HeaderRefusal(format!("{MAX_ATTEMPTS} is not a whole number")))
}

/// The headers whose names start with an allowed prefix, with the values of a repeated header joined as HTTP
/// does. A name no prefix allows is no metadata; one the admission reserves is left for it to refuse.
fn metadata(
    headers: &HeaderMap,
    allowed_prefixes: &[String],
) -> Result<BTreeMap<String, String>, HeaderRefusal> {
    let mut entries = BTreeMap::new();
    for name in headers.keys() {
        let is_custom = allowed_prefixes
            .iter()
            .any(|prefix| name.as_str().starts_with(prefix.as_str()));
        if !is_custom {
            continue;
        }
        let values: Result<Vec<&str>, _> = headers
            .get_all(name)
            .iter()
            .map(HeaderValue::to_str)
            .collect();
        let values = values.map_err(|_not_text| HeaderRefusal(format!("{name} is not text")))?;
        entries.insert(name.as_str().to_owned(), values.join(", "));
    }
    Ok(entries)
}

#[cfg(test)]
#[path = "request_headers_test.rs"]
mod request_headers_test;
