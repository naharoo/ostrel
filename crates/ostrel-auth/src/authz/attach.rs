use super::decision::{AuthzDecision, Denial};
use crate::cel::{CallIdentity, CallerIdentity};

/// The fixed rule for `Attach` and `GetCall`, independent of `authz.cancel`: the creating client, or a party in the
/// call's non-empty dedup scope. An expired or absent user token never blocks the creating client.
pub fn authorize_attach(caller: &CallerIdentity, call: &CallIdentity) -> AuthzDecision {
    if is_anonymous(caller) {
        return AuthzDecision::Deny(Denial::AnonymousCaller);
    }
    if is_creating_client(caller, call) || shares_scope(caller, call) {
        AuthzDecision::Allow
    } else {
        AuthzDecision::Deny(Denial::NotCreatingClientNorSameScope)
    }
}

/// A caller without a client id and without a dedup scope; it may neither attach to nor cancel any call, whatever the
/// rule says.
pub(super) fn is_anonymous(caller: &CallerIdentity) -> bool {
    caller.client.id.is_empty() && caller.scope.is_empty()
}

fn is_creating_client(caller: &CallerIdentity, call: &CallIdentity) -> bool {
    !caller.client.id.is_empty() && caller.client.id == call.client_id
}

fn shares_scope(caller: &CallerIdentity, call: &CallIdentity) -> bool {
    !caller.scope.is_empty() && caller.scope == call.scope
}

#[cfg(test)]
#[path = "attach_test.rs"]
mod attach_test;
