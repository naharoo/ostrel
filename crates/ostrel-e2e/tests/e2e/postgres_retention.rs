//! What the node's retention does to a Postgres Backend: a revision beyond `registry.retained_revisions` is swept
//! once the age the caps add up to has passed since a newer revision replaced it.

use std::time::Duration;

use ostrel_backend::types::SweepKind;
use ostrel_contract_fixtures::forms_contract;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::postgres::{PostgresCluster, Route};

use crate::http_support::{PRIVATE_LISTENER, Web, http_listener};
use crate::m8_revision_swept::{REVISIONS_PATH, held_revisions, revisions_held};
use crate::support::{TOKENS_OUT_OF_REACH_OF_THE_CLOCK, Test, options};

/// The longest timeout and the longer of the result retention and the dedup window, which the revision age adds a
/// day to.
const CAPS: &str = "caps:\n  max_timeout: 1h\n  max_result_retention: 1h\n  max_dedup_window: 1h\n";
const AN_HOUR: Duration = Duration::from_hours(1);
const REVISION_AGE: Duration = Duration::from_hours(26);
const ADMIN_TOKEN_LIFETIME: Duration = Duration::from_hours(24 * 30);

#[tokio::test(flavor = "multi_thread")]
async fn a_node_on_postgres_keeps_the_revisions_its_retention_says_and_sweeps_the_rest_once_they_are_old_enough()
-> Test {
    let cluster = PostgresCluster::start(
        ClusterOptions {
            extra: Extra {
                options: ConfigOptions {
                    manual_clock: true,
                    token_ttl: Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
                    ..ConfigOptions::default()
                },
                sections: vec![format!("registry:\n  retained_revisions: 1\n{CAPS}")],
                more_listeners: vec![
                    http_listener(&Web::of_clients()),
                    PRIVATE_LISTENER.to_owned(),
                ],
                ..Extra::default()
            },
            ..options(1)
        },
        Route::Direct,
    )
    .await?;
    let admin = cluster.admin_token_valid_for(ADMIN_TOKEN_LIFETIME)?;
    let first = cluster
        .push_everywhere(0, forms_contract::PACKAGE, forms_contract::DESCRIPTOR_SET)
        .await?;
    let second = cluster
        .push_everywhere(
            0,
            forms_contract::PACKAGE,
            forms_contract::NEXT_DESCRIPTOR_SET,
        )
        .await?;
    assert_eq!(first.status, 200, "{:?}", first.body);
    assert_eq!(second.status, 200, "{:?}", second.body);
    let held_before = held_revisions(&revisions_held(&cluster, &admin).await?);

    cluster
        .advance_clock(REVISION_AGE.saturating_sub(AN_HOUR))
        .await?;
    cluster.until_sweeps_passed(SweepKind::Revisions).await?;
    let held_short_of_the_age = held_revisions(&revisions_held(&cluster, &admin).await?);
    cluster.advance_clock(AN_HOUR.saturating_mul(2)).await?;
    cluster.until_sweeps_passed(SweepKind::Revisions).await?;
    let held_after = held_revisions(&revisions_held(&cluster, &admin).await?);

    assert_eq!(held_before, vec![1, 2]);
    assert_eq!(
        held_short_of_the_age,
        vec![1, 2],
        "an hour short of the age no revision is swept"
    );
    assert_eq!(
        held_after,
        vec![2],
        "past the age the revision beyond the one retained is gone from {REVISIONS_PATH}"
    );
    Ok(())
}
