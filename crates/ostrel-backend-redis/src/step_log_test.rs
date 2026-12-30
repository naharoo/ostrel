use std::time::Duration;

use super::line;
use crate::scripts::ScriptArgs;

#[test]
fn a_step_is_one_line_of_shard_script_start_wait_run_and_ids() {
    assert_eq!(
        line(
            "10.0.0.1:6379",
            "claim_invocations",
            Duration::from_micros(1_700_000_000_000_123),
            Duration::from_micros(45),
            Duration::from_micros(310),
            &["01J-call".to_owned(), "01J-claim".to_owned()],
        ),
        "10.0.0.1:6379 claim_invocations 1700000000000123 45 310 01J-call,01J-claim\n"
    );
}

#[test]
fn a_step_that_is_for_no_call_and_no_claim_says_so_with_a_dash() {
    assert_eq!(
        line(
            "10.0.0.1:6379",
            "nodes",
            Duration::from_micros(7),
            Duration::from_micros(1),
            Duration::from_micros(2),
            &[],
        ),
        "10.0.0.1:6379 nodes 7 1 2 -\n"
    );
}

#[test]
fn the_arguments_of_a_script_remember_the_ids_they_were_traced_with_in_order_and_send_none_of_them()
{
    let plain = ScriptArgs::new().text("a").text(2);

    let traced = ScriptArgs::new()
        .text("a")
        .traced(&"call-1")
        .text(2)
        .traced(&"claim-9");

    assert_eq!(traced.step_ids(), ["call-1", "claim-9"]);
    assert_eq!(format!("{traced:?}"), format!("{plain:?}"));
}
