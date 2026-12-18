//! The files the UI serves: the vendored htmx, the product's script and its stylesheet, all inside the binary.

use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};

const HTMX: &[u8] = include_bytes!("static/htmx.min.js");
const SCRIPT: &[u8] = include_bytes!("static/ostrel.js");
const STYLESHEET: &[u8] = include_bytes!("static/ostrel.css");

const JAVASCRIPT: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";

fn asset(name: &str) -> Option<(&'static str, &'static [u8])> {
    match name {
        "htmx.min.js" => Some((JAVASCRIPT, HTMX)),
        "ostrel.js" => Some((JAVASCRIPT, SCRIPT)),
        "ostrel.css" => Some((CSS, STYLESHEET)),
        _other => None,
    }
}

pub(super) fn serve_named(name: &str) -> Response {
    match asset(name) {
        Some((content_type, bytes)) => ([(CONTENT_TYPE, content_type)], bytes).into_response(),
        None => not_found(),
    }
}

pub(super) fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "no such file").into_response()
}
