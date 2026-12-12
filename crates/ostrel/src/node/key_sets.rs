//! Which key sets a node fetches in the background, so that no token waits for a first fetch.

use std::sync::Arc;

use ostrel_auth::client::{Federation, JwksCache};
use ostrel_auth::control::ControlAuth;
use ostrel_auth::user_auth::UserAuth;

/// The key-set caches of the client federation, the control issuers and the user issuers, named by issuer.
pub(super) fn warmed_key_sets(
    federation: &Federation,
    control: Option<&ControlAuth>,
    users: &UserAuth,
) -> Vec<(String, Arc<JwksCache>)> {
    federation
        .warmup_targets()
        .into_iter()
        .chain(control.into_iter().flat_map(ControlAuth::warmup_targets))
        .chain(users.warmup_targets())
        .collect()
}

#[cfg(test)]
#[path = "key_sets_test.rs"]
mod key_sets_test;
