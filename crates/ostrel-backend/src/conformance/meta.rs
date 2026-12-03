use std::time::Duration;

use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;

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

#[cfg(test)]
#[path = "meta_test.rs"]
mod meta_test;
