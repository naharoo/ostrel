//! The sweep of revisions against a real server: it stops at its batch and deletes the revisions that were
//! replaced longest ago first, whatever the order of the contracts' names and numbers.

use std::sync::Arc;
use std::time::Duration;

use crate::support::{self, NEWEST, Running, Variant};
use ostrel_backend::types::{Retention, RevisionWrite, Seq, SweepKind};
use ostrel_backend::{Backend, BoxError, LAYOUT_VERSION, ManualClock};
use ostrel_backend_postgres::PostgresBackend;
use ostrel_gateway_proto::identifiers::ContractPackage;
use ostrel_values::Ts;

const START: i64 = 1_700_000_000_000_000;
const AGE: Duration = Duration::from_secs(10);
const PACKAGES: [&str; 3] = ["acme.a.v1", "acme.b.v1", "acme.c.v1"];

fn write(package: &str, content: u64) -> Result<RevisionWrite, BoxError> {
    Ok(RevisionWrite {
        package: package.parse()?,
        content_hash: format!("sha256:{content:064x}").parse()?,
        descriptor_set: content.to_be_bytes().to_vec().into(),
        pushed_by: "admin".to_owned(),
        forced: false,
        change_summary: String::new(),
    })
}

fn package(name: &str) -> Result<ContractPackage, BoxError> {
    Ok(name.parse()?)
}

/// Three contracts that each have two revisions, the first of them replaced by the second in the order c, b, a,
/// the reverse of their names, each a second after the one before, and a sweep that keeps one revision and
/// deletes those replaced ten seconds ago, which every first revision has been by the time this returns.
async fn contracts_whose_first_revisions_were_replaced_in_the_reverse_order_of_their_names()
-> Result<(Running, Arc<PostgresBackend>), BoxError> {
    let running = support::start(Variant::Plain, NEWEST).await?;
    let schema = format!("sweeps_{}", uuid::Uuid::now_v7().simple());
    let clock = Arc::new(ManualClock::new(Ts::try_from(START)?));
    let settings = running
        .settings_within(&schema, Duration::from_secs(30))?
        .with_retention(Retention {
            revisions: std::num::NonZeroU32::MIN,
            revision_age: AGE,
            ..Retention::default()
        });
    let backend =
        Arc::new(PostgresBackend::connect_with_clock(settings, Arc::clone(&clock)).await?);
    backend.migrate(LAYOUT_VERSION).await?;
    let mut seq = 0_u64;
    let mut push = async |name: &str, content: u64| -> Result<(), BoxError> {
        backend
            .put_revision(write(name, content)?, Seq::from(seq))
            .await?;
        seq += 1;
        Ok(())
    };
    for name in PACKAGES {
        push(name, 1).await?;
    }
    for name in PACKAGES.iter().rev() {
        clock.advance(Duration::from_secs(1))?;
        push(name, 2).await?;
    }
    clock.advance(AGE + Duration::from_secs(1))?;
    Ok((running, backend))
}

async fn revisions_left(backend: &PostgresBackend) -> Result<Vec<usize>, BoxError> {
    let mut left = Vec::new();
    for name in PACKAGES {
        left.push(backend.revisions(&package(name)?).await?.len());
    }
    Ok(left)
}

#[tokio::test]
async fn a_sweep_of_revisions_stops_at_its_batch_and_the_next_takes_the_rest() {
    let (_running, backend) =
        contracts_whose_first_revisions_were_replaced_in_the_reverse_order_of_their_names()
            .await
            .unwrap();

    let first = backend.sweep(SweepKind::Revisions, 2).await.unwrap();
    let second = backend.sweep(SweepKind::Revisions, 2).await.unwrap();
    let third = backend.sweep(SweepKind::Revisions, 2).await.unwrap();

    assert_eq!((first, second, third), (2, 1, 0));
    assert_eq!(revisions_left(&backend).await.unwrap(), vec![1, 1, 1]);
}

#[tokio::test]
async fn a_sweep_of_revisions_deletes_the_revisions_replaced_longest_ago_first() {
    let (_running, backend) =
        contracts_whose_first_revisions_were_replaced_in_the_reverse_order_of_their_names()
            .await
            .unwrap();

    let mut left_after_each = Vec::new();
    for _ in 0..3 {
        assert_eq!(backend.sweep(SweepKind::Revisions, 1).await.unwrap(), 1);
        left_after_each.push(revisions_left(&backend).await.unwrap());
    }

    assert_eq!(
        left_after_each,
        vec![vec![2, 2, 1], vec![2, 1, 1], vec![1, 1, 1]],
        "the contract whose revision was replaced first, c, loses it first, though its name comes last"
    );
}
