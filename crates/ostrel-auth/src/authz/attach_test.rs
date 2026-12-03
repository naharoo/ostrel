use ostrel_config::AuthzDefaults;

use super::super::rule::CancelRule;
use super::super::test_support::{NOW, call, caller, compiler, op};
use super::*;

#[test]
fn the_creating_client_may_attach_from_another_scope() {
    assert_eq!(
        authorize_attach(
            &caller("billing", "user:bob"),
            &call("billing", "user:alice")
        ),
        AuthzDecision::Allow
    );
}

#[test]
fn the_creating_client_may_attach_without_a_scope() {
    assert_eq!(
        authorize_attach(&caller("billing", ""), &call("billing", "")),
        AuthzDecision::Allow
    );
}

#[test]
fn a_party_in_the_same_scope_may_attach_from_another_client() {
    assert_eq!(
        authorize_attach(
            &caller("portal", "user:alice"),
            &call("billing", "user:alice")
        ),
        AuthzDecision::Allow
    );
}

#[test]
fn a_party_without_a_client_id_in_the_same_scope_may_attach() {
    assert_eq!(
        authorize_attach(&caller("", "user:alice"), &call("billing", "user:alice")),
        AuthzDecision::Allow
    );
}

#[test]
fn another_client_in_another_scope_is_denied() {
    assert_eq!(
        authorize_attach(
            &caller("portal", "user:bob"),
            &call("billing", "user:alice")
        ),
        AuthzDecision::Deny(Denial::NotCreatingClientNorSameScope)
    );
}

#[test]
fn an_empty_scope_never_matches_another_client_with_an_empty_scope() {
    assert_eq!(
        authorize_attach(&caller("portal", ""), &call("billing", "")),
        AuthzDecision::Deny(Denial::NotCreatingClientNorSameScope)
    );
}

#[test]
fn an_empty_client_id_never_matches_a_call_without_a_creating_client() {
    assert_eq!(
        authorize_attach(&caller("", "user:bob"), &call("", "user:alice")),
        AuthzDecision::Deny(Denial::NotCreatingClientNorSameScope)
    );
}

#[test]
fn an_anonymous_caller_is_denied_even_for_an_anonymous_call() {
    assert_eq!(
        authorize_attach(&caller("", ""), &call("", "")),
        AuthzDecision::Deny(Denial::AnonymousCaller)
    );
}

#[test]
fn an_anonymous_caller_is_denied_for_an_identified_call() {
    assert_eq!(
        authorize_attach(&caller("", ""), &call("billing", "user:alice")),
        AuthzDecision::Deny(Denial::AnonymousCaller)
    );
}

#[test]
fn a_caller_with_a_client_id_is_not_anonymous() {
    assert!(!is_anonymous(&caller("billing", "")));
}

#[test]
fn a_caller_with_a_scope_is_not_anonymous() {
    assert!(!is_anonymous(&caller("", "user:alice")));
}

#[test]
fn a_caller_without_client_id_and_scope_is_anonymous() {
    assert!(is_anonymous(&caller("", "")));
}

/// The attach rule is fixed while `auth.authz.default_cancel` is configurable; with the built-in default they grant
/// exactly the same parties.
#[test]
fn the_attach_rule_grants_what_the_built_in_default_cancel_rule_grants() {
    let cancel =
        CancelRule::compile_config(&compiler(), &AuthzDefaults::default().default_cancel).unwrap();
    let identities = [
        ("", ""),
        ("billing", ""),
        ("portal", ""),
        ("", "user:alice"),
        ("billing", "user:alice"),
        ("portal", "user:bob"),
    ];

    for (call_client, call_scope) in identities {
        for (caller_client, caller_scope) in identities {
            let target = call(call_client, call_scope);
            let party = caller(caller_client, caller_scope);
            assert_eq!(
                authorize_attach(&party, &target) == AuthzDecision::Allow,
                cancel.authorize(&target, &party, &op(), NOW) == AuthzDecision::Allow,
                "call ({call_client:?}, {call_scope:?}), caller ({caller_client:?}, {caller_scope:?})"
            );
        }
    }
}
