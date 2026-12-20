//! What a request says its body is and what it will take back.

use axum::http::{HeaderMap, header};
use ostrel_core::admission::PayloadForm;
use ostrel_gateway_proto::detail_code::{ACCEPT_UNSUPPORTED, CONTENT_TYPE_UNSUPPORTED};

/// What the caller will take back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseForm {
    Json,
    Protobuf,
    EventStream,
}

/// Why a request's media types cannot be served, with the detail code the refusal carries.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NegotiationRefused {
    #[error(
        "the content type `{0}` is not supported: send application/json or application/x-protobuf"
    )]
    ContentType(String),
    #[error(
        "none of the media types in Accept can be served: ask for application/json, application/x-protobuf or text/event-stream"
    )]
    Accept,
}

impl NegotiationRefused {
    pub(crate) fn detail_code(&self) -> &'static str {
        match self {
            Self::ContentType(_) => CONTENT_TYPE_UNSUPPORTED,
            Self::Accept => ACCEPT_UNSUPPORTED,
        }
    }
}

/// The form of the request body, from its `Content-Type`. A missing or empty value means JSON, and a charset
/// other than UTF-8 is a content type that is not supported.
pub(crate) fn request_form(headers: &HeaderMap) -> Result<PayloadForm, NegotiationRefused> {
    let Some(value) = headers.get(header::CONTENT_TYPE) else {
        return Ok(PayloadForm::Json);
    };
    let text = value.to_str().map_err(|_not_text| {
        NegotiationRefused::ContentType(String::from_utf8_lossy(value.as_bytes()).into_owned())
    })?;
    if text.trim().is_empty() {
        return Ok(PayloadForm::Json);
    }
    let media = Media::parse(text);
    let charset_ok = media
        .parameters
        .iter()
        .filter(|(name, _)| name == "charset")
        .all(|(_, value)| value.eq_ignore_ascii_case("utf-8"));
    match media.essence.as_str() {
        "application/json" if charset_ok => Ok(PayloadForm::Json),
        "application/x-protobuf" | "application/protobuf" if charset_ok => {
            Ok(PayloadForm::Protobuf)
        }
        _ => Err(NegotiationRefused::ContentType(text.to_owned())),
    }
}

/// The form of the response, from `Accept`: the best of the media types it lists that this edge can write, by
/// quality and then by position. Where `Accept` is missing or lists a wildcard, the form follows the request.
pub(crate) fn response_form(
    headers: &HeaderMap,
    request: PayloadForm,
) -> Result<ResponseForm, NegotiationRefused> {
    let same_as_request = match request {
        PayloadForm::Json => ResponseForm::Json,
        PayloadForm::Protobuf => ResponseForm::Protobuf,
    };
    let values: Vec<&str> = headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    if values.is_empty() {
        return Ok(same_as_request);
    }
    let mut offered: Vec<(u16, usize, ResponseForm)> = Vec::new();
    for (position, item) in values.iter().flat_map(|value| value.split(',')).enumerate() {
        let media = Media::parse(item);
        let form = match media.essence.as_str() {
            "application/json" => Some(ResponseForm::Json),
            "application/x-protobuf" | "application/protobuf" => Some(ResponseForm::Protobuf),
            "text/event-stream" => Some(ResponseForm::EventStream),
            "*/*" | "application/*" => Some(same_as_request),
            _ => None,
        };
        let weight = media.weight();
        if let Some(form) = form
            && weight > 0
        {
            offered.push((weight, position, form));
        }
    }
    offered.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    offered
        .first()
        .map(|(_, _, form)| *form)
        .ok_or(NegotiationRefused::Accept)
}

/// Whether a call can be followed as events for a request with this `Accept`: it is missing, or the most specific
/// range that covers the event stream (the type itself, then `text/*`, then `*/*`) has a quality above zero. Unlike
/// a status, which is written in the form the request is in, a call that is followed has one form.
pub(crate) fn accepts_event_stream(headers: &HeaderMap) -> bool {
    let mut lines = headers.get_all(header::ACCEPT).iter().peekable();
    if lines.peek().is_none() {
        return true;
    }
    lines
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(Media::parse)
        .filter_map(|media| {
            let specificity = match media.essence.as_str() {
                "text/event-stream" => 3,
                "text/*" => 2,
                "*/*" => 1,
                _ => return None,
            };
            Some((specificity, media.weight()))
        })
        .max()
        .is_some_and(|(_, weight)| weight > 0)
}

/// A media type with its parameters, as a header lists it.
struct Media {
    essence: String,
    parameters: Vec<(String, String)>,
}

impl Media {
    fn parse(text: &str) -> Self {
        let mut parts = text.split(';');
        let essence = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
        let parameters = parts
            .filter_map(|parameter| parameter.split_once('='))
            .map(|(name, value)| {
                (
                    name.trim().to_ascii_lowercase(),
                    value.trim().trim_matches('"').to_owned(),
                )
            })
            .collect();
        Self {
            essence,
            parameters,
        }
    }

    /// The quality of the media type in thousandths; one that is not a number from 0 to 1 with at most three
    /// decimals is 0, which is not acceptable.
    fn weight(&self) -> u16 {
        let Some((_, quality)) = self.parameters.iter().find(|(name, _)| name == "q") else {
            return 1_000;
        };
        thousandths(quality).unwrap_or(0)
    }
}

/// A `qvalue`: `0` or `1`, then optionally a point and up to three digits, none of them above zero after a `1`.
fn thousandths(quality: &str) -> Option<u16> {
    let (whole, decimals) = quality.split_once('.').unwrap_or((quality, ""));
    if decimals.len() > 3 || !decimals.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    let fraction = format!("{decimals:0<3}").parse::<u16>().ok()?;
    match whole {
        "0" => Some(fraction),
        "1" if fraction == 0 => Some(1_000),
        _ => None,
    }
}

#[cfg(test)]
#[path = "negotiation_test.rs"]
mod negotiation_test;
