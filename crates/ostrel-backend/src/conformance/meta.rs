use std::time::Duration;

use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::{Backend, BackendError};

pub async fn f1_now_is_monotonic_non_decreasing<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();

    let first = backend.now().await?;
    let repeated = backend.now().await?;
    let advanced = fixture.clock().advance(Duration::from_micros(1))?;
    let after_advance = backend.now().await?;

    assert_eq!(
        first,
        conformance_start(),
        "backend time follows the injected clock"
    );
    assert_eq!(
        repeated, first,
        "backend time stands still while the clock does"
    );
    assert_eq!(
        after_advance, advanced,
        "backend time follows the injected clock"
    );
    Ok(())
}

pub async fn f114_migrate_sets_the_layout_version_idempotently<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();

    let before = backend.layout_version().await?;
    backend.migrate(1).await?;
    let migrated = backend.layout_version().await?;
    backend.migrate(1).await?;
    let migrated_again = backend.layout_version().await?;
    let below_the_first = backend.migrate(0).await;

    assert_eq!(before, None, "a new Backend has no layout");
    assert_eq!(migrated, Some(1), "migrate writes the layout version");
    assert_eq!(migrated_again, Some(1), "migrating again changes nothing");
    assert!(
        matches!(below_the_first, Err(BackendError::Invalid { .. })),
        "layout versions start at 1: {below_the_first:?}"
    );
    assert_eq!(
        backend.layout_version().await?,
        Some(1),
        "a rejected migration keeps the layout"
    );
    Ok(())
}

#[cfg(test)]
#[path = "meta_test.rs"]
mod meta_test;
