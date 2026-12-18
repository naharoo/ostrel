//! `ostrel contract push` as an operator runs it, against the control port of a node.

use ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET;
use ostrel_e2e::descriptors::Contract;

use crate::support::{BILLING_PACKAGE, Test, cluster_serving_contracts};

#[tokio::test(flavor = "multi_thread")]
async fn the_binary_pushes_a_compatible_revision_and_exits_zero_and_exits_one_with_the_violations_of_a_breaking_one()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let token = cluster.admin_token()?;
    let control = cluster.node(1).control_url();
    let additive = Contract::of(DESCRIPTOR_SET)?.with_rpc("Invoices", "Archive")?;
    let breaking = Contract::of(DESCRIPTOR_SET)?.with_request_type(
        "Invoices",
        "Issue",
        ".acme.billing.v1.Invoice",
    )?;
    let additive_file = cluster.dir().join("billing-additive.binpb");
    let breaking_file = cluster.dir().join("billing-breaking.binpb");
    std::fs::write(&additive_file, &additive.descriptor_set)?;
    std::fs::write(&breaking_file, &breaking.descriptor_set)?;

    let accepted = cluster
        .run_cli(
            &token,
            &[
                "contract",
                "push",
                "--package",
                BILLING_PACKAGE,
                "--server",
                &control,
                &additive_file.display().to_string(),
            ],
        )
        .await?;
    let refused = cluster
        .run_cli(
            &token,
            &[
                "contract",
                "push",
                "--package",
                BILLING_PACKAGE,
                "--server",
                &control,
                &breaking_file.display().to_string(),
            ],
        )
        .await?;

    assert_eq!(
        (accepted.code, accepted.stderr.as_str()),
        (Some(0), ""),
        "{accepted:?}"
    );
    assert_eq!(
        accepted.stdout,
        format!(
            "revision 2 ({}): compatible with revision 1\n",
            additive.content_hash
        )
    );
    assert_eq!(refused.code, Some(1), "{refused:?}");
    assert_eq!(refused.stdout, "");
    assert_eq!(
        refused.stderr,
        "acme.billing.v1.Invoices/Issue: RPC_TYPES_CHANGED: the request and response types changed from (acme.billing.v1.IssueRequest, acme.billing.v1.Invoice) to (acme.billing.v1.Invoice, acme.billing.v1.Invoice)\n"
    );
    Ok(())
}
