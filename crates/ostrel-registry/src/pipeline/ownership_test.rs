use std::time::SystemTime;

use ostrel_auth::cel::CompileError;
use ostrel_config::{CelExpression, OwnershipRule};

use super::*;
use crate::pipeline::test_support::{
    acme_team, admin, cel_compiler, config, orders_ci, orders_team, stranger, stranger_ci,
};

fn ownership() -> Ownership {
    Ownership::compile(&config().registry.ownership, &cel_compiler()).expect("test rules compile")
}

fn authorize(
    principal: &ControlPrincipal,
    package: &str,
    mode: PushMode,
) -> Result<(), OwnershipError> {
    ownership().authorize(principal, package, mode, SystemTime::UNIX_EPOCH)
}

#[test]
fn the_rule_of_the_longest_matching_prefix_decides() {
    assert_eq!(
        (
            authorize(&orders_team(), "acme.orders.v1", PushMode::Normal),
            authorize(&acme_team(), "acme.orders.v1", PushMode::Normal),
        ),
        (
            Ok(()),
            Err(OwnershipError::NotOwner {
                package: "acme.orders.v1".to_owned(),
                prefix: "acme.orders.".to_owned(),
            })
        )
    );
}

#[test]
fn a_shorter_prefix_decides_where_no_longer_one_matches() {
    assert_eq!(
        (
            authorize(&acme_team(), "acme.billing.v1", PushMode::Normal),
            authorize(&orders_team(), "acme.billing.v1", PushMode::Normal),
        ),
        (
            Ok(()),
            Err(OwnershipError::NotOwner {
                package: "acme.billing.v1".to_owned(),
                prefix: "acme.".to_owned(),
            })
        )
    );
}

#[test]
fn a_package_no_prefix_matches_is_pushed_only_by_an_admin() {
    assert_eq!(
        (
            authorize(&stranger(), "globex.v1", PushMode::Normal),
            authorize(&orders_team(), "globex.v1", PushMode::Normal),
            authorize(&admin(), "globex.v1", PushMode::Normal),
        ),
        (
            Err(OwnershipError::AdminOnly {
                package: "globex.v1".to_owned(),
            }),
            Err(OwnershipError::AdminOnly {
                package: "globex.v1".to_owned(),
            }),
            Ok(())
        )
    );
}

#[test]
fn an_admin_pushes_under_any_prefix_whatever_its_rule_says() {
    assert_eq!(
        authorize(&admin(), "acme.orders.v1", PushMode::Normal),
        Ok(())
    );
}

#[test]
fn a_rule_that_fails_to_evaluate_denies() {
    assert_eq!(
        authorize(&acme_team(), "acme.broken.v1", PushMode::Normal),
        Err(OwnershipError::NotOwner {
            package: "acme.broken.v1".to_owned(),
            prefix: "acme.broken.".to_owned(),
        })
    );
}

#[test]
fn prefixes_match_text_not_package_segments() {
    assert_eq!(
        authorize(&acme_team(), "acmeco.v1", PushMode::Normal),
        Err(OwnershipError::AdminOnly {
            package: "acmeco.v1".to_owned(),
        })
    );
}

#[test]
fn force_is_only_for_an_admin() {
    assert_eq!(
        (
            authorize(&orders_team(), "acme.orders.v1", PushMode::Force),
            authorize(&admin(), "acme.orders.v1", PushMode::Force),
        ),
        (
            Err(OwnershipError::ForceRequiresAdmin {
                subject: "olga".to_owned(),
            }),
            Ok(())
        )
    );
}

#[test]
fn force_by_a_non_admin_is_rejected_before_ownership_is_looked_at() {
    assert_eq!(
        authorize(&stranger(), "globex.v1", PushMode::Force),
        Err(OwnershipError::ForceRequiresAdmin {
            subject: "sam".to_owned(),
        })
    );
}

#[test]
fn a_principal_with_no_role_is_decided_by_the_rule_of_its_prefix_alone() {
    assert_eq!(
        (
            authorize(&orders_ci(), "acme.orders.v1", PushMode::Normal),
            authorize(&stranger_ci(), "acme.orders.v1", PushMode::Normal),
        ),
        (
            Ok(()),
            Err(OwnershipError::NotOwner {
                package: "acme.orders.v1".to_owned(),
                prefix: "acme.orders.".to_owned(),
            })
        )
    );
}

#[test]
fn a_package_no_prefix_matches_is_not_pushed_by_a_principal_with_no_role() {
    assert_eq!(
        authorize(&orders_ci(), "globex.v1", PushMode::Normal),
        Err(OwnershipError::AdminOnly {
            package: "globex.v1".to_owned(),
        })
    );
}

#[test]
fn a_principal_with_no_role_never_forces_a_push_even_under_a_prefix_it_owns() {
    assert_eq!(
        authorize(&orders_ci(), "acme.orders.v1", PushMode::Force),
        Err(OwnershipError::ForceRequiresAdmin {
            subject: "ci-orders".to_owned(),
        })
    );
}

#[test]
fn a_rule_that_does_not_compile_is_reported_with_its_index() {
    let rules = [
        OwnershipRule {
            prefix: "acme.".to_owned(),
            allow: CelExpression::new("true"),
        },
        OwnershipRule {
            prefix: "globex.".to_owned(),
            allow: CelExpression::new("request.id == 'x'"),
        },
    ];

    assert_eq!(
        Ownership::compile(&rules, &cel_compiler()).map(|_| ()),
        Err(OwnershipRuleError {
            index: 1,
            source: CompileError::UnknownVariable {
                name: "request".to_owned(),
            },
        })
    );
}

#[test]
fn ownership_error_messages_name_the_package_and_the_rule() {
    assert_eq!(
        [
            OwnershipError::ForceRequiresAdmin {
                subject: "olga".to_owned(),
            }
            .to_string(),
            OwnershipError::AdminOnly {
                package: "globex.v1".to_owned(),
            }
            .to_string(),
            OwnershipError::NotOwner {
                package: "acme.orders.v1".to_owned(),
                prefix: "acme.orders.".to_owned(),
            }
            .to_string(),
        ],
        [
            "olga is not an admin, and only an admin may force a push",
            "no registry.ownership prefix matches globex.v1, so only an admin may push it",
            "the registry.ownership rule of prefix `acme.orders.` does not allow pushing acme.orders.v1",
        ]
    );
}
