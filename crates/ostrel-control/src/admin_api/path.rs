//! The parameters a route's path names, decoded.

use axum::extract::{FromRequestParts, Path, Request};
use serde::de::DeserializeOwned;

/// The path parameters of `request`, or `None` when they are not what the route declares.
pub(super) async fn params<T: DeserializeOwned + Send>(request: Request) -> Option<T> {
    let (mut parts, _body) = request.into_parts();
    Path::<T>::from_request_parts(&mut parts, &())
        .await
        .ok()
        .map(|Path(params)| params)
}
