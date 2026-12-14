use std::num::NonZeroU32;
use std::time::Duration;

use super::*;

#[test]
fn the_default_retention_is_seven_days_of_audit_and_twenty_revisions_kept_for_eight_days_and_four_hours()
 {
    assert_eq!(
        Retention::default(),
        Retention {
            audit: Duration::from_hours(168),
            revisions: NonZeroU32::new(20).unwrap(),
            revision_age: Duration::from_hours(196),
        }
    );
}
