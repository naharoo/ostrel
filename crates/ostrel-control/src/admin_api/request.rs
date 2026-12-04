//! The body of a contract check or push: the package, the descriptor set and the force flag.

use axum::body::Bytes;
use axum::extract::multipart::MultipartError;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Request};
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

/// The largest body the Admin API accepts.
pub(super) const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

/// A contract upload as the Admin API received it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ContractUpload {
    pub package: String,
    pub descriptor_set: Bytes,
    pub force: bool,
}

/// Why an upload was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum UploadError {
    #[error("the request body is not valid JSON: {detail}")]
    InvalidJson { detail: String },
    #[error("the request names no `{field}`")]
    MissingField { field: &'static str },
    #[error("the request has an unknown field `{field}`")]
    UnknownField { field: String },
    #[error("the request names `{field}` twice")]
    RepeatedField { field: String },
    #[error("the request's `{field}` is invalid: {detail}")]
    InvalidField { field: &'static str, detail: String },
    #[error("the descriptor set is not base64")]
    InvalidBase64,
    #[error("the request body is not a valid multipart body: {detail}")]
    MalformedMultipart { detail: String },
    #[error("the request's content type `{content_type}` is not supported")]
    UnsupportedMediaType { content_type: String },
    #[error("the request body could not be read")]
    UnreadableBody,
    #[error("the request body is larger than {limit} bytes")]
    PayloadTooLarge { limit: usize },
}

/// The upload a request carries, read according to its content type.
pub(super) async fn read(request: Request) -> Result<ContractUpload, UploadError> {
    let content_type = content_type(&request);
    if content_type.starts_with("multipart/form-data") {
        return read_multipart(request).await;
    }
    if content_type.starts_with("application/json") {
        return read_json(request).await;
    }
    Err(UploadError::UnsupportedMediaType { content_type })
}

async fn read_json(request: Request) -> Result<ContractUpload, UploadError> {
    if content_length(&request).is_some_and(|length| length > MAX_BODY_BYTES) {
        return Err(UploadError::PayloadTooLarge {
            limit: MAX_BODY_BYTES,
        });
    }
    let body = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .map_err(|_error| UploadError::UnreadableBody)?;
    from_json(&body)
}

async fn read_multipart(mut request: Request) -> Result<ContractUpload, UploadError> {
    DefaultBodyLimit::max(MAX_BODY_BYTES).apply(&mut request);
    let mut multipart = Multipart::from_request(request, &())
        .await
        .map_err(|rejection| UploadError::MalformedMultipart {
            detail: rejection.body_text(),
        })?;
    let mut parts = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| multipart_error(&error))?
    {
        // A field the body does not name is an unnamed field, which from_parts refuses as an unknown one.
        let name = field.name().unwrap_or_default().to_owned();
        let bytes = field
            .bytes()
            .await
            .map_err(|error| multipart_error(&error))?;
        parts.push((name, bytes));
    }
    from_parts(parts)
}

/// The upload a JSON body carries: the package, the base64 descriptor set and the force flag.
pub(super) fn from_json(body: &[u8]) -> Result<ContractUpload, UploadError> {
    let value: Value = serde_json::from_slice(body).map_err(|error| UploadError::InvalidJson {
        detail: error.to_string(),
    })?;
    let object = value.as_object().ok_or_else(|| UploadError::InvalidJson {
        detail: "the request body is not a JSON object".to_owned(),
    })?;
    for field in object.keys() {
        if !matches!(field.as_str(), "package" | "descriptor_set" | "force") {
            return Err(UploadError::UnknownField {
                field: field.clone(),
            });
        }
    }
    let package = match object.get("package") {
        Some(Value::String(package)) => package.clone(),
        Some(_) => {
            return Err(UploadError::InvalidField {
                field: "package",
                detail: "it is not a string".to_owned(),
            });
        }
        None => return Err(UploadError::MissingField { field: "package" }),
    };
    let descriptor_set = match object.get("descriptor_set") {
        Some(Value::String(encoded)) => decode(encoded)?,
        Some(_) => {
            return Err(UploadError::InvalidField {
                field: "descriptor_set",
                detail: "it is not a string".to_owned(),
            });
        }
        None => {
            return Err(UploadError::MissingField {
                field: "descriptor_set",
            });
        }
    };
    let force = match object.get("force") {
        Some(Value::Bool(force)) => *force,
        Some(_) => {
            return Err(UploadError::InvalidField {
                field: "force",
                detail: "it is not a boolean".to_owned(),
            });
        }
        None => false,
    };
    Ok(ContractUpload {
        package,
        descriptor_set,
        force,
    })
}

/// The upload the parts of a multipart body carry: the package, the binary descriptor set and the force flag.
pub(super) fn from_parts(parts: Vec<(String, Bytes)>) -> Result<ContractUpload, UploadError> {
    let mut package = None;
    let mut descriptor_set = None;
    let mut force = None;
    for (name, bytes) in parts {
        match name.as_str() {
            "package" => {
                if package.is_some() {
                    return Err(UploadError::RepeatedField { field: name });
                }
                package = Some(String::from_utf8(bytes.to_vec()).map_err(|_error| {
                    UploadError::InvalidField {
                        field: "package",
                        detail: "it is not text".to_owned(),
                    }
                })?);
            }
            "descriptor_set" => {
                if descriptor_set.is_some() {
                    return Err(UploadError::RepeatedField { field: name });
                }
                descriptor_set = Some(bytes);
            }
            "force" => {
                if force.is_some() {
                    return Err(UploadError::RepeatedField { field: name });
                }
                force = Some(parse_force(&bytes)?);
            }
            _ => return Err(UploadError::UnknownField { field: name }),
        }
    }
    Ok(ContractUpload {
        package: package.ok_or(UploadError::MissingField { field: "package" })?,
        descriptor_set: descriptor_set.ok_or(UploadError::MissingField {
            field: "descriptor_set",
        })?,
        force: force.unwrap_or(false),
    })
}

/// The media type the request announces, empty when it announces none; `read` refuses an empty one as a media
/// type it does not read.
fn content_type(request: &Request) -> String {
    request
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

/// The body length the request announces, or `None` when it announces none this node can read. The limit is
/// enforced on the body as it is read either way, so a missing or unreadable length only costs the early refusal.
fn content_length(request: &Request) -> Option<usize> {
    request
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .parse()
        .ok()
}

fn decode(encoded: &str) -> Result<Bytes, UploadError> {
    STANDARD
        .decode(encoded)
        .map(Bytes::from)
        .map_err(|_error| UploadError::InvalidBase64)
}

fn parse_force(bytes: &[u8]) -> Result<bool, UploadError> {
    match std::str::from_utf8(bytes) {
        Ok("true") => Ok(true),
        Ok("false") => Ok(false),
        _ => Err(UploadError::InvalidField {
            field: "force",
            detail: "it is not `true` or `false`".to_owned(),
        }),
    }
}

fn multipart_error(error: &MultipartError) -> UploadError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        UploadError::PayloadTooLarge {
            limit: MAX_BODY_BYTES,
        }
    } else {
        UploadError::MalformedMultipart {
            detail: error.body_text(),
        }
    }
}

#[cfg(test)]
#[path = "request_test.rs"]
mod request_test;
