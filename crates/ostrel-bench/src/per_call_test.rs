use super::{PerCallError, node_cpu_line, tenths};

#[test]
fn a_total_over_calls_is_told_in_tenths_rounded_down() {
    assert_eq!(tenths(300, 30).unwrap(), "10.0");
    assert_eq!(tenths(1, 3).unwrap(), "0.3");
    assert_eq!(tenths(2, 3).unwrap(), "0.6");
    assert_eq!(tenths(0, 5).unwrap(), "0.0");
    assert_eq!(tenths(2_750_000, 30).unwrap(), "91666.6");
    assert_eq!(tenths(u64::MAX, 1).unwrap(), "18446744073709551615.0");
}

#[test]
fn a_figure_per_call_of_no_calls_is_an_error_and_not_a_zero() {
    assert_eq!(tenths(5, 0), Err(PerCallError::NoCalls));
    assert_eq!(
        PerCallError::NoCalls.to_string(),
        "a figure per call was asked of a window of no calls"
    );
}

#[test]
fn the_node_cpu_per_call_is_its_ticks_over_the_ticks_of_a_second_and_the_calls() {
    assert_eq!(
        node_cpu_line("HTTP", 3, 100, 1_000).unwrap(),
        "node CPU per call over HTTP: 30.0 us (3 ticks of 100 a second over 1000 calls)"
    );
    assert_eq!(
        node_cpu_line("unary call, 64 in flight", 7, 100, 2_000).unwrap(),
        "node CPU per call over unary call, 64 in flight: 35.0 us (7 ticks of 100 a second over 2000 calls)"
    );
}

#[test]
fn a_node_that_used_no_ticks_used_no_cpu_and_that_is_told_as_zero_because_it_was_read() {
    assert_eq!(
        node_cpu_line("HTTP", 0, 100, 1_000).unwrap(),
        "node CPU per call over HTTP: 0.0 us (0 ticks of 100 a second over 1000 calls)"
    );
}

#[test]
fn no_calls_or_no_ticks_in_a_second_is_an_error() {
    assert_eq!(node_cpu_line("HTTP", 3, 100, 0), Err(PerCallError::NoCalls));
    assert_eq!(
        node_cpu_line("HTTP", 3, 0, 1_000),
        Err(PerCallError::NoTicksPerSecond)
    );
    assert_eq!(
        PerCallError::NoTicksPerSecond.to_string(),
        "the machine counts no ticks in a second: CPU time cannot be told in microseconds"
    );
}
