//! The parameters a route's path names, decoded.

use axum::body::Body;
use axum::extract::{FromRequestParts, Path, Request};
use serde::de::DeserializeOwned;

/// The path parameters of `request`, or `None` when they are not what the route declares.
pub(super) async fn params<T: DeserializeOwned + Send>(request: Request) -> Option<T> {
    params_and_body(request).await.0
}

/// The path parameters of `request`, or `None` when they are not what the route declares, and its body.
pub(super) async fn params_and_body<T: DeserializeOwned + Send>(
    request: Request,
) -> (Option<T>, Body) {
    let (mut parts, body) = request.into_parts();
    let params = Path::<T>::from_request_parts(&mut parts, &())
        .await
        .ok()
        .map(|Path(params)| params);
    (params, body)
}
