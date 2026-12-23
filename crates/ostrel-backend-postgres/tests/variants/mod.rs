//! What each way of reaching the server (the six variants of the conformance runs) is, besides the catalogue:
//! the privileges of the least-privilege role, what a pooler is told, and that the database's clock is read
//! through every variant.

use crate::support::{self, NEWEST, SERVING_ROLE, Variant};

async fn privilege_of_the_serving_role(admin_url: &str, privilege: &str) -> String {
    support::ask(
        admin_url,
        &format!(
            "SELECT has_database_privilege('{SERVING_ROLE}', 'postgres', '{privilege}')::text"
        ),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn the_least_privilege_role_may_connect_to_the_database_and_hold_nothing_else_on_it() {
    let running = support::start(Variant::LeastPrivilege, NEWEST)
        .await
        .unwrap();

    let held = [
        privilege_of_the_serving_role(running.admin_url(), "CONNECT").await,
        privilege_of_the_serving_role(running.admin_url(), "CREATE").await,
        privilege_of_the_serving_role(running.admin_url(), "TEMPORARY").await,
    ];

    assert_eq!(
        held,
        ["true", "false", "false"],
        "CONNECT, CREATE, TEMPORARY"
    );
}
