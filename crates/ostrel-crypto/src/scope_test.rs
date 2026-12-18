use ostrel_config::DekScope as Granularity;

use super::*;

#[test]
fn the_cluster_scope_has_no_tenant_and_no_op() {
    assert_eq!(DekScope::cluster().tenant(), "-");
    assert_eq!(DekScope::cluster().op(), "*");
}

#[test]
fn a_cluster_granularity_gives_every_tenant_and_op_the_cluster_scope() {
    assert_eq!(
        DekScope::of(Granularity::Cluster, "acme", "acme.orders.v1/Create"),
        DekScope::cluster()
    );
}

#[test]
fn a_tenant_granularity_keeps_the_tenant_and_drops_the_op() {
    let scope = DekScope::of(Granularity::Tenant, "acme", "acme.orders.v1/Create");

    assert_eq!((scope.tenant(), scope.op()), ("acme", "*"));
}

#[test]
fn a_tenant_op_granularity_keeps_both() {
    let scope = DekScope::of(Granularity::TenantOp, "acme", "acme.orders.v1/Create");

    assert_eq!(
        (scope.tenant(), scope.op()),
        ("acme", "acme.orders.v1/Create")
    );
}

#[test]
fn scopes_of_different_tenants_or_ops_differ() {
    let one = DekScope::of(Granularity::TenantOp, "acme", "a/B");

    assert_ne!(one, DekScope::of(Granularity::TenantOp, "globex", "a/B"));
    assert_ne!(one, DekScope::of(Granularity::TenantOp, "acme", "a/C"));
}
