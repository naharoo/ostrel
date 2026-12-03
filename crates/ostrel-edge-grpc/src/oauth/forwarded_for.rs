use std::net::IpAddr;

use axum::http::HeaderMap;
use axum::http::header::HeaderName;

pub(super) const X_FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

/// An `X-Forwarded-For` the request cannot be trusted to have meant: its hops count for nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MalformedForwardedFor;

/// The `X-Forwarded-For` hops, left-most first, across every line of the header. Every hop must be a bare IP
/// address.
pub(super) fn forwarded_for(headers: &HeaderMap) -> Result<Vec<IpAddr>, MalformedForwardedFor> {
    let mut hops = Vec::new();
    for line in headers.get_all(X_FORWARDED_FOR) {
        let line = line
            .to_str()
            .map_err(|_not_visible_ascii| MalformedForwardedFor)?;
        for hop in line.split(',') {
            hops.push(
                hop.trim_matches([' ', '\t'])
                    .parse()
                    .map_err(|_not_an_address| MalformedForwardedFor)?,
            );
        }
    }
    Ok(hops)
}

#[cfg(test)]
#[path = "forwarded_for_test.rs"]
mod forwarded_for_test;
