use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::authz::{AuthzDefaultRules, Denial};
use ostrel_auth::cel::{Attributes, ClientIdentity};
use ostrel_backend::types::{BranchRecord, CallRecord, CallState};
use ostrel_config::{AuthzDefaults, CelExpression};
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, OpIdError};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use ostrel_registry::latest_revisions::LatestRevisions;

use super::*;
use crate::test_backend::FakeBackend;
use crate::test_support::{
    authz_defaults, backend_clock, cel_compiler, config, orders_revision, synced_revisions,
};

const CREATE: &str = "acme.orders.v1.Orders/Create";
const SEALED: &str = "acme.orders.v1.Orders/Sealed";
const BILLING_ONLY: &str = "acme.orders.v1.Orders/BillingOnly";
const GARBLED_CANCEL: &str = "acme.orders.v1.Orders/GarbledCancel";
const TEAM_SCOPED: &str = "acme.orders.v1.Orders/TeamScoped";

/// `Create` takes the cluster's own cancel rule, `Sealed` lets nobody cancel, `BillingOnly` lets one Client,
/// `GarbledCancel`'s rule names a function no node has, so it no longer compiles, and `TeamScoped` scopes its
/// keys by a label a Client need not carry.
const CONTRACT: &str = r#"
message CreateOrder { string sku = 1; uint32 quantity = 2; }
message Order { string id = 1; }
service Orders {
  rpc Create(CreateOrder) returns (Order);
  rpc Sealed(CreateOrder) returns (Order) { option (ostrel.op) = { authz: { cancel: "false" } }; }
  rpc BillingOnly(CreateOrder) returns (Order) {
    option (ostrel.op) = { authz: { cancel: "caller.client.id == 'billing-app'" } };
  }
  rpc GarbledCancel(CreateOrder) returns (Order) {
    option (ostrel.op) = { authz: { cancel: "cancels(call.id)" } };
  }
  rpc TeamScoped(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      idempotency: { key_header: true, scope: "client.labels['team']" }
    };
  }
}
"#;

/// The node's loaded revisions, holding the contract above.
async fn latest() -> Arc<LatestRevisions> {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(CONTRACT, 1));
    synced_revisions(&backend).await
}

fn caller(client_id: &str, tenant: &str) -> Caller {
    let labels = if tenant.is_empty() {
        BTreeMap::new()
    } else {
        BTreeMap::from([("tenant".to_owned(), tenant.to_owned())])
    };
    Caller {
        client: ClientIdentity {
            id: client_id.to_owned(),
            labels,
        },
        user: Attributes::default(),
        tenant: tenant.to_owned(),
        anonymous: false,
    }
}

/// A running call of `op` that `client_id` made in `scope`.
fn record(call_id: CallId, op: &str, client_id: &str, scope: &str) -> CallRecord {
    CallRecord {
        forwarded_token: None,
        init: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op.to_owned(),
            client_id: client_id.to_owned(),
            scope: scope.to_owned(),
            ..CallRecordInit::default()
        },
        dedup: None,
        admitted_at: Ts::UNIX_EPOCH,
        deadline: Ts::UNIX_EPOCH,
        wait_until: None,
        state: CallState::Running,
        cancel: None,
        collect: None,
        branches: vec![BranchRecord {
            scheduled_retries: Vec::new(),
            dispatched: Vec::new(),
            queued_group: None,
            passed_over: Vec::new(),
            branch: Branch::Unicast,
            state: CallState::Running,
            current_attempt: AttemptNumber::FIRST,
            retries: 0,
            redeliveries: 0,
            pending_outcome: None,
            outcome: None,
            attempts: Vec::new(),
        }],
        decided_outcome: None,
        progress: None,
        outcome: None,
        expires_at: None,
        span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
    }
}

/// A call of `Create` that `orders-app` made in the `acme` tenant's scope.
fn of_orders_app(call_id: CallId) -> CallRecord {
    record(call_id, CREATE, "orders-app", "tenant:acme")
}

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH
}

/// The cluster's authorization defaults with `default_cancel` replaced.
fn cancel_default(expression: &str) -> AuthzDefaultRules {
    AuthzDefaultRules::compile(
        &cel_compiler(),
        &AuthzDefaults {
            default_cancel: CelExpression::new(expression),
            ..config().auth.authz
        },
    )
    .expect("the test cancel default compiles")
}

/// Runs `body` with the node's call rules, which borrow the loaded revisions and the compiled defaults.
macro_rules! with_authz {
    ($latest:expr, $defaults:expr, |$authz:ident| $body:block) => {{
        let cel = cel_compiler();
        let defaults = $defaults;
        let $authz = CallAuthz::new($latest, &cel, &defaults);
        $body
    }};
}

#[tokio::test]
async fn the_client_that_made_the_call_may_attach_to_it() {
    let latest = latest().await;
    let call_id = CallId::generate();

    let allowed = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_attach(
            &caller("orders-app", "acme"),
            call_id,
            &of_orders_app(call_id),
        )
    });

    assert_eq!(allowed, Ok(()));
}

#[tokio::test]
async fn a_party_of_the_calls_own_dedup_scope_may_attach_to_it() {
    let latest = latest().await;
    let call_id = CallId::generate();
    let another = record(call_id, CREATE, "someone-else", "tenant:acme");

    let allowed = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_attach(&caller("orders-app", "acme"), call_id, &another)
    });

    assert_eq!(
        allowed,
        Ok(()),
        "the caller's own scope is computed with the op's scope expression"
    );
}

#[tokio::test]
async fn a_party_that_neither_made_the_call_nor_shares_its_scope_may_not_attach() {
    let latest = latest().await;
    let call_id = CallId::generate();

    let refused = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_attach(&caller("billing-app", ""), call_id, &of_orders_app(call_id))
    });

    assert_eq!(
        refused,
        Err(NotAuthorized::Denied {
            call_id,
            denial: Denial::NotCreatingClientNorSameScope,
        })
    );
}

#[tokio::test]
async fn an_anonymous_party_may_not_attach_to_any_call() {
    let latest = latest().await;
    let call_id = CallId::generate();
    let unidentified = record(call_id, CREATE, "", "");

    let refused = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_attach(&caller("", ""), call_id, &unidentified)
    });

    assert_eq!(
        refused,
        Err(NotAuthorized::Denied {
            call_id,
            denial: Denial::AnonymousCaller,
        }),
        "a party with neither a client id nor a scope matches no call, not even an unidentified one"
    );
}

#[tokio::test]
async fn the_client_that_made_the_call_may_cancel_it_under_the_clusters_own_rule() {
    let latest = latest().await;
    let call_id = CallId::generate();

    let allowed = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_cancel(
            &caller("orders-app", "acme"),
            call_id,
            &of_orders_app(call_id),
            now(),
        )
    });

    assert_eq!(allowed, Ok(()));
}

#[tokio::test]
async fn a_party_the_clusters_own_rule_does_not_allow_may_not_cancel() {
    let latest = latest().await;
    let call_id = CallId::generate();

    let refused = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_cancel(
            &caller("billing-app", ""),
            call_id,
            &of_orders_app(call_id),
            now(),
        )
    });

    assert_eq!(
        refused,
        Err(NotAuthorized::Denied {
            call_id,
            denial: Denial::RuleNotSatisfied,
        })
    );
}

#[tokio::test]
async fn an_anonymous_party_may_not_cancel_any_call() {
    let latest = latest().await;
    let call_id = CallId::generate();

    let refused = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_cancel(
            &caller("", ""),
            call_id,
            &record(call_id, CREATE, "", ""),
            now(),
        )
    });

    assert_eq!(
        refused,
        Err(NotAuthorized::Denied {
            call_id,
            denial: Denial::AnonymousCaller,
        }),
        "no rule can let an anonymous party cancel"
    );
}

#[tokio::test]
async fn a_cluster_that_denies_every_cancel_denies_the_client_that_made_the_call_too() {
    let latest = latest().await;
    let call_id = CallId::generate();

    let refused = with_authz!(&latest, cancel_default("false"), |authz| {
        authz.authorize_cancel(
            &caller("orders-app", "acme"),
            call_id,
            &of_orders_app(call_id),
            now(),
        )
    });

    assert_eq!(
        refused,
        Err(NotAuthorized::Denied {
            call_id,
            denial: Denial::RuleNotSatisfied,
        }),
        "the cancel rule is read from the configuration, not built into the node"
    );
}

#[tokio::test]
async fn a_cluster_that_denies_every_cancel_still_lets_the_client_that_made_the_call_attach() {
    let latest = latest().await;
    let call_id = CallId::generate();

    let allowed = with_authz!(&latest, cancel_default("false"), |authz| {
        authz.authorize_attach(
            &caller("orders-app", "acme"),
            call_id,
            &of_orders_app(call_id),
        )
    });

    assert_eq!(
        allowed,
        Ok(()),
        "the attach rule is fixed and independent of the cancel rule"
    );
}

#[tokio::test]
async fn an_ops_own_cancel_rule_wins_over_the_clusters() {
    let latest = latest().await;
    let call_id = CallId::generate();
    let billing_only = record(call_id, BILLING_ONLY, "orders-app", "tenant:acme");

    let answers = with_authz!(&latest, authz_defaults(), |authz| {
        [
            authz.authorize_cancel(&caller("billing-app", ""), call_id, &billing_only, now()),
            authz.authorize_cancel(&caller("orders-app", "acme"), call_id, &billing_only, now()),
        ]
    });

    assert_eq!(
        answers,
        [
            Ok(()),
            Err(NotAuthorized::Denied {
                call_id,
                denial: Denial::RuleNotSatisfied,
            }),
        ],
        "the op's rule lets the Client it names cancel and refuses the one that made the call"
    );
}

#[tokio::test]
async fn an_op_that_lets_nobody_cancel_refuses_every_party() {
    let latest = latest().await;
    let call_id = CallId::generate();
    let sealed = record(call_id, SEALED, "orders-app", "tenant:acme");

    let refused = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_cancel(&caller("orders-app", "acme"), call_id, &sealed, now())
    });

    assert_eq!(
        refused,
        Err(NotAuthorized::Denied {
            call_id,
            denial: Denial::RuleNotSatisfied,
        })
    );
}

#[tokio::test]
async fn a_cancel_rule_that_no_longer_compiles_refuses_the_cancel() {
    let latest = latest().await;
    let call_id = CallId::generate();
    let garbled = record(call_id, GARBLED_CANCEL, "orders-app", "tenant:acme");

    let refused = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_cancel(&caller("orders-app", "acme"), call_id, &garbled, now())
    });

    assert!(
        matches!(&refused, Err(NotAuthorized::RuleUncompilable { call_id: of, .. }) if *of == call_id),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_call_whose_record_names_no_op_id_is_never_authorized() {
    let latest = latest().await;
    let call_id = CallId::generate();
    let nameless = record(call_id, "Orders", "orders-app", "tenant:acme");

    let refused = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_attach(&caller("orders-app", "acme"), call_id, &nameless)
    });

    assert_eq!(
        refused,
        Err(NotAuthorized::OpNotAnOpId {
            call_id,
            named: "Orders".to_owned(),
            error: OpIdError::MissingMethodSeparator,
        })
    );
}

#[tokio::test]
async fn a_call_of_an_op_this_node_holds_no_policy_for_is_never_authorized() {
    let latest = latest().await;
    let call_id = CallId::generate();
    let unknown = record(
        call_id,
        "acme.orders.v1.Orders/Vanished",
        "orders-app",
        "tenant:acme",
    );

    let refused = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_attach(&caller("orders-app", "acme"), call_id, &unknown)
    });

    assert_eq!(
        refused,
        Err(NotAuthorized::NoPolicy { call_id }),
        "a node that cannot read the op's policy cannot compute the party's scope, so it refuses"
    );
}

#[tokio::test]
async fn a_party_whose_dedup_scope_cannot_be_computed_is_never_authorized() {
    let latest = latest().await;
    let call_id = CallId::generate();
    let team_scoped = record(call_id, TEAM_SCOPED, "orders-app", "team:orders");

    let refused = with_authz!(&latest, authz_defaults(), |authz| {
        authz.authorize_attach(&caller("orders-app", "acme"), call_id, &team_scoped)
    });

    assert_eq!(
        refused,
        Err(NotAuthorized::ScopeUnresolved { call_id }),
        "the op scopes its keys by a label this Client does not carry, so no rule can read its scope"
    );
}
