use std::time::Duration;

use ostrel_gateway_proto::identifiers::ContractPackage;

use super::samples::{package, rev, revision_write, seq};
use super::{
    BackendFactory, CONFORMANCE_RETENTION, ConformanceError, ConformanceFixture, conformance_start,
};
use crate::types::{PutRevision, RevisionNumber, SweepKind};
use crate::{Backend, BackendError};

const STEP: Duration = Duration::from_secs(10);
const MICRO: Duration = Duration::from_micros(1);

fn age() -> Duration {
    CONFORMANCE_RETENTION.revision_age
}

/// Moves the fixture's clock to `offset` after the conformance start, which must not be behind it.
fn move_to<B: Backend>(
    fixture: &ConformanceFixture<B>,
    offset: Duration,
) -> Result<(), ConformanceError> {
    let now = fixture.clock().advance(Duration::ZERO)?;
    let target = u64::try_from(conformance_start().unix_micros())
        .ok()
        .and_then(|start| start.checked_add(u64::try_from(offset.as_micros()).ok()?))
        .ok_or(ConformanceError::Setup {
            what: "an offset within backend time",
        })?;
    let behind = u64::try_from(now.unix_micros())
        .ok()
        .and_then(|now| target.checked_sub(now))
        .ok_or(ConformanceError::Setup {
            what: "a clock that is not past the offset",
        })?;
    fixture.clock().advance(Duration::from_micros(behind))?;
    Ok(())
}

/// Pushes `contents` to `package` as successive revisions, each at the offset given with it.
async fn push_at<B: Backend>(
    fixture: &ConformanceFixture<B>,
    package: &ContractPackage,
    pushes: &[(&str, Duration)],
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    for (content, offset) in pushes {
        move_to(fixture, *offset)?;
        let current = backend.contracts(seq(0)).await?.seq;
        let put = backend
            .put_revision(revision_write(package, content), current)
            .await?;
        if !matches!(put, PutRevision::Written { .. }) {
            return Err(ConformanceError::Setup {
                what: "a push that writes a revision",
            });
        }
    }
    Ok(())
}

/// `n` pushes `STEP` apart from `from`, named `<prefix>-1`, `<prefix>-2`, ...
fn series(prefix: &str, from: Duration, n: u32) -> Vec<(String, Duration)> {
    (0..n)
        .map(|i| (format!("{prefix}-{}", i + 1), from + STEP * i))
        .collect()
}

async fn push_series<B: Backend>(
    fixture: &ConformanceFixture<B>,
    package: &ContractPackage,
    series: &[(String, Duration)],
) -> Result<(), ConformanceError> {
    let pushes: Vec<(&str, Duration)> = series
        .iter()
        .map(|(content, at)| (content.as_str(), *at))
        .collect();
    push_at(fixture, package, &pushes).await
}

async fn kept<B: Backend>(
    fixture: &ConformanceFixture<B>,
    package: &ContractPackage,
) -> Result<Vec<RevisionNumber>, BackendError> {
    Ok(fixture
        .backend()
        .revisions(package)
        .await?
        .into_iter()
        .map(|meta| meta.revision)
        .collect())
}

fn numbers(of: &[u32]) -> Vec<RevisionNumber> {
    of.iter().map(|number| rev(*number)).collect()
}

pub async fn f376_a_revision_within_the_retained_count_is_kept_whatever_its_age<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let orders = package("acme.orders.v1");
    push_series(&fixture, &orders, &series("orders", Duration::ZERO, 3)).await?;
    move_to(&fixture, age() * 10)?;

    assert_eq!(
        fixture.backend().sweep(SweepKind::Revisions, 10).await?,
        0,
        "as many revisions as the count are kept however old they are"
    );
    assert_eq!(kept(&fixture, &orders).await?, numbers(&[1, 2, 3]));
    Ok(())
}

pub async fn f377_a_revision_beyond_the_count_is_kept_until_the_bound_has_passed_since_it_stopped_being_the_latest<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    push_series(&fixture, &orders, &series("orders", Duration::ZERO, 4)).await?;
    let first_stopped_being_latest = STEP;

    move_to(
        &fixture,
        (first_stopped_being_latest + age()).saturating_sub(MICRO),
    )?;
    assert_eq!(
        backend.sweep(SweepKind::Revisions, 10).await?,
        0,
        "a microsecond before the bound has passed since the revision was replaced, it is kept"
    );
    assert_eq!(kept(&fixture, &orders).await?, numbers(&[1, 2, 3, 4]));

    move_to(&fixture, first_stopped_being_latest + age())?;
    assert_eq!(
        backend.sweep(SweepKind::Revisions, 10).await?,
        1,
        "once the bound has passed since the revision was replaced, it is deleted"
    );
    assert_eq!(kept(&fixture, &orders).await?, numbers(&[2, 3, 4]));
    assert_eq!(
        backend.revision(&orders, rev(1)).await?,
        None,
        "a deleted revision cannot be read"
    );
    assert_eq!(
        backend
            .revision(&orders, rev(2))
            .await?
            .map(|revision| revision.meta.revision),
        Some(rev(2)),
        "the revision after it is still read"
    );
    Ok(())
}

pub async fn f378_the_latest_revision_is_never_swept_however_old<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    push_series(&fixture, &orders, &series("orders", Duration::ZERO, 1)).await?;
    move_to(&fixture, age() * 10)?;

    assert_eq!(
        backend.sweep(SweepKind::Revisions, 10).await?,
        0,
        "the only revision of a contract is the latest and is not swept"
    );
    assert_eq!(kept(&fixture, &orders).await?, numbers(&[1]));
    Ok(())
}

pub async fn f379_the_revisions_of_two_contracts_are_swept_independently<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let billing = package("acme.billing.v1");
    push_series(&fixture, &orders, &series("orders", Duration::ZERO, 4)).await?;
    let billing_from = age().saturating_sub(STEP * 6);
    push_series(&fixture, &billing, &series("billing", billing_from, 4)).await?;

    move_to(&fixture, STEP + age())?;
    assert_eq!(
        backend.sweep(SweepKind::Revisions, 10).await?,
        1,
        "only the revision of orders whose bound has passed is deleted, though a revision of billing is older \
         than the count and was pushed before it"
    );
    assert_eq!(kept(&fixture, &orders).await?, numbers(&[2, 3, 4]));
    assert_eq!(kept(&fixture, &billing).await?, numbers(&[1, 2, 3, 4]));

    move_to(&fixture, billing_from + STEP + age())?;
    assert_eq!(
        backend.sweep(SweepKind::Revisions, 10).await?,
        1,
        "the bound of a revision of billing runs from the push that replaced it"
    );
    assert_eq!(kept(&fixture, &billing).await?, numbers(&[2, 3, 4]));
    assert_eq!(
        kept(&fixture, &orders).await?,
        numbers(&[2, 3, 4]),
        "the sweep of billing leaves orders as it was"
    );
    Ok(())
}

pub async fn f380_a_revision_sweep_deletes_the_oldest_up_to_its_batch_and_a_second_finds_nothing_more<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    push_series(&fixture, &orders, &series("orders", Duration::ZERO, 6)).await?;
    move_to(&fixture, age() * 10)?;

    assert_eq!(
        backend.sweep(SweepKind::Calls, 10).await?,
        0,
        "a sweep of another kind deletes no revision"
    );
    assert_eq!(
        backend.sweep(SweepKind::Revisions, 2).await?,
        2,
        "a sweep deletes no more than its batch"
    );
    assert_eq!(
        kept(&fixture, &orders).await?,
        numbers(&[3, 4, 5, 6]),
        "the oldest revisions go first"
    );
    assert_eq!(
        backend.sweep(SweepKind::Revisions, 10).await?,
        1,
        "the next sweep deletes the one revision beyond the count that is left"
    );
    assert_eq!(kept(&fixture, &orders).await?, numbers(&[4, 5, 6]));
    assert_eq!(
        backend.sweep(SweepKind::Revisions, 10).await?,
        0,
        "a sweep that finds nothing past its bound deletes nothing"
    );
    assert_eq!(kept(&fixture, &orders).await?, numbers(&[4, 5, 6]));
    Ok(())
}

pub async fn f381_a_revision_sweep_leaves_the_contracts_sequence_and_the_revision_numbers_as_they_were<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    push_series(&fixture, &orders, &series("orders", Duration::ZERO, 4)).await?;
    move_to(&fixture, age() * 10)?;
    assert_eq!(backend.sweep(SweepKind::Revisions, 10).await?, 1);

    let changes = backend.contracts(seq(4)).await?;
    assert_eq!(changes.seq, seq(4), "a sweep does not advance the sequence");
    assert_eq!(
        changes.changes,
        Vec::new(),
        "a sweep changes nothing a node holds, which is the latest revision"
    );
    let put = backend
        .put_revision(revision_write(&orders, "orders-5"), seq(4))
        .await?;
    assert_eq!(
        put,
        PutRevision::Written {
            seq: seq(5),
            revision: rev(5)
        },
        "the number of a deleted revision is not handed out again"
    );
    Ok(())
}
