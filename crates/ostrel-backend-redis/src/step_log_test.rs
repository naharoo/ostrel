use std::time::Duration;

use super::line;

#[test]
fn a_step_is_one_line_of_shard_script_start_wait_and_run_in_microseconds() {
    assert_eq!(
        line(
            "10.0.0.1:6379",
            "claim_invocations",
            Duration::from_micros(1_700_000_000_000_123),
            Duration::from_micros(45),
            Duration::from_micros(310),
        ),
        "10.0.0.1:6379 claim_invocations 1700000000000123 45 310\n"
    );
}
