use std::collections::BTreeMap;
use std::time::SystemTime;

use ostrel_auth::cel::{
    AnonymousCallerKey, Attributes, CelEnvironment, ClientIdentity, CompiledExpression,
    RequestSchema, Variables,
};
use ostrel_backend::types::{QuotaCheck, quota_key_hash};
use ostrel_config::CelExpression;
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_registry::op_policy::PolicyField;
use prost_reflect::{DynamicMessage, MessageDescriptor, Value};

use super::*;
use crate::admission::caller::Caller;
use crate::admission::rejection::Rejection;
use crate::test_support::{cel_compiler, op, orders_revision};

fn create_order_type() -> MessageDescriptor {
    static POOL: std::sync::OnceLock<prost_reflect::DescriptorPool> = std::sync::OnceLock::new();
    let pool = POOL.get_or_init(|| {
        let revision = orders_revision(crate::test_support::ORDERS_CONTRACT, 1);
        prost_reflect::DescriptorPool::decode(revision.descriptor_set.as_ref()).unwrap()
    });
    pool.get_message_by_name("acme.orders.v1.CreateOrder")
        .unwrap()
}

fn create_order() -> DynamicMessage {
    let mut message = DynamicMessage::new(create_order_type());
    message.set_field_by_name("sku", Value::String("A-1".to_owned()));
    message.set_field_by_name("quantity", Value::U32(2));
    message
}

fn caller(client_id: &str, tenant: &str) -> Caller {
    Caller {
        client: ClientIdentity {
            id: client_id.to_owned(),
            labels: BTreeMap::new(),
        },
        user: Attributes::default(),
        tenant: tenant.to_owned(),
        anonymous: false,
    }
}

fn definition(
    name: &str,
    key: &str,
    source: QuotaSource,
    enforcement: Enforcement,
) -> QuotaDefinition {
    QuotaDefinition {
        name: name.to_owned(),
        key: CelExpression::new(key),
        terms: QuotaTerms::Rate {
            rate_per_second: 4.0,
            burst: 8,
        },
        enforcement,
        source,
    }
}

fn resolve(
    definitions: &[QuotaDefinition],
    caller: &Caller,
) -> Result<Vec<AppliedQuota>, Rejection> {
    resolve_for("acme.orders.v1.Orders/Create", definitions, caller)
}

fn resolve_for(
    op_id: &str,
    definitions: &[QuotaDefinition],
    caller: &Caller,
) -> Result<Vec<AppliedQuota>, Rejection> {
    let op: OpId = op(op_id);
    let request = create_order();
    let context = CallContext {
        op: &op,
        caller,
        request: &request,
        now: SystemTime::UNIX_EPOCH,
    };
    resolve_quotas(definitions, &context, &cel_compiler())
}

fn rate(name: &str, key: &str) -> QuotaDefinition {
    definition(name, key, QuotaSource::Cluster, Enforcement::Exact)
}

#[test]
fn a_quota_is_held_under_the_key_its_expression_computes_for_the_call() {
    let applied = resolve(
        &[
            rate("per-tenant", "tenant"),
            rate("per-client", "client.id"),
        ],
        &caller("orders-app", "acme"),
    )
    .unwrap();

    assert_eq!(
        applied,
        vec![
            AppliedQuota {
                name: "per-tenant".to_owned(),
                owner: None,
                key: "acme".to_owned(),
                anonymous: false,
                terms: QuotaTerms::Rate {
                    rate_per_second: 4.0,
                    burst: 8
                },
                enforcement: Enforcement::Exact,
            },
            AppliedQuota {
                name: "per-client".to_owned(),
                owner: None,
                key: "orders-app".to_owned(),
                anonymous: false,
                terms: QuotaTerms::Rate {
                    rate_per_second: 4.0,
                    burst: 8
                },
                enforcement: Enforcement::Exact,
            },
        ]
    );
}

#[test]
fn a_quota_whose_key_is_empty_is_not_applied_to_the_call_and_the_others_are() {
    let applied = resolve(
        &[
            rate("per-tenant", "tenant"),
            rate("per-client", "client.id"),
        ],
        &caller("orders-app", ""),
    )
    .unwrap();

    let names: Vec<&str> = applied.iter().map(|quota| quota.name.as_str()).collect();
    assert_eq!(names, ["per-client"]);
}

#[test]
fn a_caller_whose_client_and_tenant_are_empty_but_identified_is_held_to_no_quota_keyed_by_who_calls()
 {
    let applied = resolve(
        &[
            rate("per-tenant", "tenant"),
            rate("per-client", "client.id"),
        ],
        &caller("", ""),
    )
    .unwrap();

    assert_eq!(applied, Vec::new());
}

#[test]
fn a_quota_of_the_op_may_be_keyed_by_the_request() {
    let applied = resolve(
        &[definition(
            "per-sku",
            "request.sku",
            QuotaSource::Op,
            Enforcement::Exact,
        )],
        &caller("orders-app", ""),
    )
    .unwrap();

    assert_eq!(applied[0].key, "A-1");
}

#[test]
fn a_quota_of_the_cluster_cannot_read_the_request() {
    let compiled = cel_compiler()
        .compile_config_expression::<String>(
            CelEnvironment::QuotaKey(RequestSchema::Unavailable),
            "request.sku",
        )
        .map(|_compiled| ())
        .unwrap_err();

    assert_eq!(
        resolve(
            &[definition(
                "per-sku",
                "request.sku",
                QuotaSource::Cluster,
                Enforcement::Exact
            )],
            &caller("orders-app", ""),
        ),
        Err(Rejection::ExpressionUncompilable {
            field: PolicyField::Quotas,
            error: compiled,
        })
    );
}

#[test]
fn a_key_that_fails_to_evaluate_rejects_the_call() {
    let source = "client.labels['team']";
    let who = caller("orders-app", "");
    let compiled: CompiledExpression<String> = cel_compiler()
        .compile_config_expression(CelEnvironment::QuotaKey(RequestSchema::Unavailable), source)
        .unwrap();
    let error = compiled
        .evaluate(&Variables::Call {
            client: &who.client,
            user: &who.user,
            tenant: &who.tenant,
            request: &create_order(),
            op: &op("acme.orders.v1.Orders/Create"),
            now: SystemTime::UNIX_EPOCH,
        })
        .unwrap_err();

    assert_eq!(
        resolve(&[rate("per-team", source)], &who),
        Err(Rejection::QuotaKeyUnresolved(error))
    );
}

#[test]
fn only_the_exact_quotas_go_to_the_backend_each_under_the_hash_of_its_name_and_key_with_the_op_leading_the_name_of_its_own()
 {
    let applied = resolve(
        &[
            definition(
                "exact-rate",
                "tenant",
                QuotaSource::Cluster,
                Enforcement::Exact,
            ),
            definition(
                "local-rate",
                "tenant",
                QuotaSource::Cluster,
                Enforcement::Local,
            ),
            QuotaDefinition {
                terms: QuotaTerms::Concurrency { max_in_flight: 3 },
                ..definition(
                    "exact-slots",
                    "client.id",
                    QuotaSource::Op,
                    Enforcement::Exact,
                )
            },
        ],
        &caller("orders-app", "acme"),
    )
    .unwrap();

    assert_eq!(
        exact_checks(&applied),
        vec![
            QuotaCheck::Rate {
                name: "exact-rate".to_owned(),
                key_hash: quota_key_hash("c10:exact-rate", "acme"),
                rate_per_second: 4.0,
                burst: 8,
            },
            QuotaCheck::Concurrency {
                name: "exact-slots".to_owned(),
                key_hash: quota_key_hash(
                    "o28:acme.orders.v1.Orders/Create11:exact-slots",
                    "orders-app"
                ),
                max_in_flight: 3,
            },
        ]
    );
}

#[test]
fn the_quotas_of_a_call_enforced_locally_are_the_local_ones() {
    let applied = resolve(
        &[
            definition(
                "exact-rate",
                "tenant",
                QuotaSource::Cluster,
                Enforcement::Exact,
            ),
            definition(
                "local-rate",
                "tenant",
                QuotaSource::Cluster,
                Enforcement::Local,
            ),
        ],
        &caller("orders-app", "acme"),
    )
    .unwrap();

    let local: Vec<&str> = local_quotas(&applied)
        .map(|quota| quota.name.as_str())
        .collect();

    assert_eq!(local, ["local-rate"]);
}

#[test]
fn a_key_that_reads_the_subject_of_a_user_nobody_identified_rejects_the_call() {
    let who = caller("orders-app", "acme");
    let compiled: CompiledExpression<String> = cel_compiler()
        .compile_config_expression(
            CelEnvironment::QuotaKey(RequestSchema::Unavailable),
            "user.subject",
        )
        .unwrap();
    let error = compiled
        .evaluate(&Variables::Call {
            client: &who.client,
            user: &who.user,
            tenant: &who.tenant,
            request: &create_order(),
            op: &op("acme.orders.v1.Orders/Create"),
            now: SystemTime::UNIX_EPOCH,
        })
        .unwrap_err();

    assert_eq!(
        resolve(&[rate("per-user", "user.subject")], &who),
        Err(Rejection::QuotaKeyUnresolved(error))
    );
}

#[test]
fn an_ops_own_quota_is_counted_under_its_op_and_a_cluster_quota_is_shared_by_its_ops() {
    let own = [definition(
        "per-sku",
        "client.id",
        QuotaSource::Op,
        Enforcement::Exact,
    )];
    let shared = [definition(
        "per-sku",
        "client.id",
        QuotaSource::Cluster,
        Enforcement::Exact,
    )];
    let party = caller("orders-app", "acme");
    let hashes = |definitions: &[QuotaDefinition], op: &str| {
        let applied = resolve_for(op, definitions, &party).unwrap();
        applied
            .iter()
            .map(AppliedQuota::key_hash)
            .collect::<Vec<_>>()
    };

    let own_create = hashes(&own, "acme.orders.v1.Orders/Create");
    let own_reporting = hashes(&own, "acme.orders.v1.Orders/Reporting");
    let shared_create = hashes(&shared, "acme.orders.v1.Orders/Create");
    let shared_reporting = hashes(&shared, "acme.orders.v1.Orders/Reporting");

    assert_eq!(
        [
            own_create == own_reporting,
            shared_create == shared_reporting,
            own_create == shared_create,
        ],
        [false, true, false]
    );
    assert_eq!(
        shared_create,
        vec![quota_key_hash("c7:per-sku", "orders-app")],
        "a cluster quota is counted under a cluster domain, its name and its key"
    );
}

mod hash_domains {
    use proptest::prelude::*;

    use super::*;

    const OPS: [&str; 2] = [
        "acme.orders.v1.Orders/Create",
        "acme.orders.v1.Orders/Reporting",
    ];

    fn piece() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                Just('a'),
                Just('o'),
                Just('c'),
                Just('1'),
                Just(':'),
                Just('\0')
            ],
            0..5,
        )
        .prop_map(|chars| chars.into_iter().collect())
    }

    /// A name or key, or one that spells out how the other domain writes an op's name.
    fn text() -> impl Strategy<Value = String> {
        prop_oneof![
            piece(),
            (0..OPS.len(), piece()).prop_map(|(op, rest)| format!("{}\0{rest}", OPS[op])),
            (0..OPS.len(), piece()).prop_map(|(op, rest)| format!(
                "o{}:{}{rest}",
                OPS[op].len(),
                OPS[op]
            )),
        ]
    }

    fn quota() -> impl Strategy<Value = Spec> {
        (proptest::option::of(0..OPS.len()), text(), text())
    }

    fn applied((owner, name, key): &Spec) -> AppliedQuota {
        AppliedQuota {
            name: name.clone(),
            owner: owner.map(|index| op(OPS[index])),
            key: key.clone(),
            anonymous: false,
            terms: QuotaTerms::Rate {
                rate_per_second: 4.0,
                burst: 8,
            },
            enforcement: Enforcement::Exact,
        }
    }

    /// The quota that spells the same bytes the other domain would: an op's own quota as a cluster quota named
    /// after its op, and the other way round.
    fn lookalike((owner, name, key): &Spec) -> Spec {
        match owner {
            Some(index) => (None, format!("{}\0{name}", OPS[*index]), key.clone()),
            None => OPS
                .iter()
                .position(|op| name.starts_with(&format!("{op}\0")))
                .map_or_else(
                    || (None, name.clone(), format!("{key}\0")),
                    |index| {
                        let rest = name
                            .strip_prefix(&format!("{}\0", OPS[index]))
                            .unwrap_or_default();
                        (Some(index), rest.to_owned(), key.clone())
                    },
                ),
        }
    }

    type Spec = (Option<usize>, String, String);

    fn pair() -> impl Strategy<Value = (Spec, Spec)> {
        prop_oneof![
            (quota(), quota()),
            quota().prop_map(|a| {
                let b = lookalike(&a);
                (a, b)
            }),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20_000))]

        #[test]
        fn distinct_owners_names_and_keys_never_share_a_counter((a, b) in pair()) {
            prop_assert_eq!(a == b, applied(&a).key_hash() == applied(&b).key_hash());
        }
    }
}

fn nobody() -> Caller {
    caller("", "")
}

#[test]
fn a_key_that_computes_to_nothing_for_a_caller_nobody_identified_is_what_the_warning_says_it_is() {
    for key in [
        "client.id",
        "tenant",
        "has(user.subject) ? user.subject : client.id",
    ] {
        assert_eq!(
            cel_compiler().anonymous_caller_key(key, ""),
            AnonymousCallerKey::LeftOut,
            "key `{key}`"
        );
        assert_eq!(
            resolve(&[rate("q", key)], &nobody()),
            Ok(Vec::new()),
            "key `{key}`"
        );
    }
}

#[test]
fn a_key_that_cannot_be_computed_for_a_caller_nobody_identified_is_what_the_warning_says_it_is() {
    for key in [
        "user.subject",
        "client.labels.team",
        "client.id + '/' + user.subject",
    ] {
        assert_eq!(
            cel_compiler().anonymous_caller_key(key, ""),
            AnonymousCallerKey::Rejected,
            "key `{key}`"
        );
        assert!(
            matches!(
                resolve(&[rate("q", key)], &nobody()),
                Err(Rejection::QuotaKeyUnresolved(_))
            ),
            "key `{key}`"
        );
    }
}

#[test]
fn a_key_that_computes_to_something_for_a_caller_nobody_identified_is_what_the_warning_says_it_is()
{
    let key = "has(user.subject) ? user.subject : 'anonymous'";
    assert_eq!(
        cel_compiler().anonymous_caller_key(key, ""),
        AnonymousCallerKey::Applied
    );

    let applied = resolve(&[rate("q", key)], &nobody()).unwrap();

    assert_eq!(
        applied
            .iter()
            .map(|quota| quota.key.as_str())
            .collect::<Vec<_>>(),
        ["anonymous"]
    );
}

fn anonymous() -> Caller {
    Caller {
        client: ClientIdentity::default(),
        user: Attributes::default(),
        tenant: String::new(),
        anonymous: true,
    }
}

fn client_only(client_id: &str) -> Caller {
    caller(client_id, "")
}

fn user_only(subject: &str) -> Caller {
    Caller {
        client: ClientIdentity::default(),
        user: [(
            "subject".to_owned(),
            ostrel_auth::cel::AttributeValue::String(subject.to_owned()),
        )]
        .into_iter()
        .collect(),
        tenant: String::new(),
        anonymous: false,
    }
}

fn client_and_user(client_id: &str, subject: &str) -> Caller {
    Caller {
        client: client_only(client_id).client,
        ..user_only(subject)
    }
}

fn the_only_one(applied: Vec<AppliedQuota>) -> AppliedQuota {
    assert_eq!(applied.len(), 1, "{applied:?}");
    applied.into_iter().next().unwrap()
}

#[test]
fn a_caller_nobody_identified_is_counted_under_the_one_key_all_such_callers_share_where_its_key_is_empty()
 {
    let applied = the_only_one(resolve(&[rate("per-client", "client.id")], &anonymous()).unwrap());

    assert_eq!(applied.key, ANONYMOUS_KEY);
    assert!(applied.anonymous);
}

#[test]
fn two_callers_nobody_identified_share_one_counter() {
    let first = the_only_one(resolve(&[rate("per-client", "client.id")], &anonymous()).unwrap());
    let second = the_only_one(resolve(&[rate("per-client", "client.id")], &anonymous()).unwrap());

    assert_eq!(first.key_hash(), second.key_hash());
}

#[test]
fn a_caller_nobody_identified_is_counted_apart_from_an_identified_caller_whose_key_spells_the_shared_key()
 {
    let spelled = format!("'{ANONYMOUS_KEY}'");
    let identified =
        the_only_one(resolve(&[rate("q", &spelled)], &client_only("orders-app")).unwrap());
    let nobody = the_only_one(resolve(&[rate("q", "client.id")], &anonymous()).unwrap());

    assert_eq!(identified.key, ANONYMOUS_KEY);
    assert!(!identified.anonymous);
    assert_ne!(identified.key_hash(), nobody.key_hash());
}

#[test]
fn the_exact_check_of_a_caller_nobody_identified_is_held_under_the_shared_counter() {
    let nobody = resolve(&[rate("per-client", "client.id")], &anonymous()).unwrap();
    let spelled = resolve(
        &[rate("per-client", &format!("'{ANONYMOUS_KEY}'"))],
        &client_only("orders-app"),
    )
    .unwrap();

    let (nobody, spelled) = (exact_checks(&nobody), exact_checks(&spelled));
    assert_eq!((nobody.len(), spelled.len()), (1, 1));
    assert_ne!(nobody, spelled);
}

#[test]
fn a_caller_nobody_identified_keeps_a_key_that_computes_to_something() {
    let applied = the_only_one(resolve(&[rate("q", "'everyone'")], &anonymous()).unwrap());

    assert_eq!(applied.key, "everyone");
    assert!(!applied.anonymous);
}

#[test]
fn a_caller_nobody_identified_is_still_rejected_where_its_key_cannot_be_computed() {
    assert!(matches!(
        resolve(&[rate("q", "user.subject")], &anonymous()),
        Err(Rejection::QuotaKeyUnresolved(_))
    ));
}

#[test]
fn a_client_alone_whose_key_is_empty_applies_no_quota_where_the_anonymous_caller_does() {
    assert_eq!(
        resolve(&[rate("q", "tenant")], &client_only("orders-app")),
        Ok(Vec::new())
    );
    assert_eq!(
        resolve(&[rate("q", "tenant")], &anonymous()).unwrap().len(),
        1
    );
}

#[test]
fn a_client_alone_is_counted_by_its_client_id() {
    let applied =
        the_only_one(resolve(&[rate("q", "client.id")], &client_only("orders-app")).unwrap());

    assert_eq!(applied.key, "orders-app");
    assert!(!applied.anonymous);
}

#[test]
fn a_user_alone_is_not_anonymous_so_its_quota_keyed_by_the_client_applies_none() {
    assert_eq!(
        resolve(&[rate("q", "client.id")], &user_only("alice")),
        Ok(Vec::new())
    );
    assert_eq!(
        resolve(&[rate("q", "tenant")], &user_only("alice")),
        Ok(Vec::new())
    );
}

#[test]
fn users_alone_are_counted_apart_by_their_subject() {
    let alice = the_only_one(resolve(&[rate("q", "user.subject")], &user_only("alice")).unwrap());
    let bob = the_only_one(resolve(&[rate("q", "user.subject")], &user_only("bob")).unwrap());
    let nobody = the_only_one(resolve(&[rate("q", "tenant")], &anonymous()).unwrap());

    assert_eq!((alice.key.as_str(), alice.anonymous), ("alice", false));
    assert_ne!(alice.key_hash(), bob.key_hash());
    assert_ne!(alice.key_hash(), nobody.key_hash());
    assert_ne!(bob.key_hash(), nobody.key_hash());
}

#[test]
fn a_client_with_a_user_reads_both_and_is_not_anonymous() {
    let who = client_and_user("orders-app", "alice");
    let applied = resolve(
        &[
            rate("per-client", "client.id"),
            rate("per-user", "user.subject"),
        ],
        &who,
    )
    .unwrap();

    assert_eq!(
        applied
            .iter()
            .map(|quota| (quota.key.as_str(), quota.anonymous))
            .collect::<Vec<_>>(),
        [("orders-app", false), ("alice", false)]
    );
}

#[test]
fn only_an_empty_key_of_a_caller_nobody_identified_is_replaced_never_that_of_an_identified_one() {
    let keyed_by_the_client = [rate("q", "client.id")];

    let counted: Vec<usize> = [
        anonymous(),
        client_only("orders-app"),
        user_only("alice"),
        client_and_user("", "alice"),
    ]
    .iter()
    .map(|who| resolve(&keyed_by_the_client, who).unwrap().len())
    .collect();

    assert_eq!(counted, [1, 1, 0, 0]);
}
