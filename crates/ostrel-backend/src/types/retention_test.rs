use std::num::NonZeroU32;
use std::time::Duration;

use super::*;

#[test]
fn the_default_retention_is_seven_days_of_audit_and_twenty_revisions() {
    assert_eq!(
        Retention::default(),
        Retention {
            audit: Duration::from_secs(604_800),
            revisions: NonZeroU32::new(20).unwrap(),
        }
    );
}
