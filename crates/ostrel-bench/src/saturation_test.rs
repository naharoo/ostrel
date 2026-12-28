use std::time::Duration;

use super::{SaturationError, saturation_line};
use crate::window_lines::NodeCpu;

const TWO_SECONDS: Duration = Duration::from_secs(2);

fn node(ticks: u64) -> NodeCpu {
    NodeCpu {
        ticks,
        per_second: 100,
    }
}

#[test]
fn the_line_tells_each_component_as_a_share_of_what_it_can_use_and_names_the_busiest() {
    let line = saturation_line(
        "unary call, 64 in flight",
        TWO_SECONDS,
        node(300),
        2,
        &[1_800_000, 600_000],
    )
    .expect("the window is not empty");

    assert_eq!(
        line,
        "saturation over unary call, 64 in flight: node 75.0% of 2 CPUs; shard 0 90.0% of 1 CPU; shard 1 30.0% of 1 CPU; busiest: shard 0 (90.0%)"
    );
}

#[test]
fn the_node_is_the_busiest_when_it_is_the_highest_share() {
    let line = saturation_line("row", TWO_SECONDS, node(380), 2, &[1_000_000])
        .expect("the window is not empty");

    assert_eq!(
        line,
        "saturation over row: node 95.0% of 2 CPUs; shard 0 50.0% of 1 CPU; busiest: node (95.0%)"
    );
}

#[test]
fn a_tie_goes_to_the_node() {
    let line = saturation_line("row", TWO_SECONDS, node(400), 2, &[2_000_000])
        .expect("the window is not empty");

    assert_eq!(
        line,
        "saturation over row: node 100.0% of 2 CPUs; shard 0 100.0% of 1 CPU; busiest: node (100.0%)"
    );
}

#[test]
fn a_share_above_the_whole_is_told_as_it_is() {
    let line = saturation_line("row", TWO_SECONDS, node(100), 2, &[2_400_000])
        .expect("the window is not empty");

    assert!(
        line.ends_with("shard 0 120.0% of 1 CPU; busiest: shard 0 (120.0%)"),
        "{line}"
    );
}

#[test]
fn a_rig_with_no_shard_read_tells_the_node_alone() {
    let line = saturation_line("row", TWO_SECONDS, node(100), 2, &[])
        .expect("the window is not empty");

    assert_eq!(
        line,
        "saturation over row: node 25.0% of 2 CPUs; busiest: node (25.0%)"
    );
}

#[test]
fn an_empty_window_is_refused() {
    assert_eq!(
        saturation_line("row", Duration::ZERO, node(1), 2, &[1]),
        Err(SaturationError::NoWindow)
    );
}

#[test]
fn a_node_with_no_cpus_or_a_clock_with_no_ticks_is_refused() {
    assert_eq!(
        saturation_line("row", TWO_SECONDS, node(1), 0, &[1]),
        Err(SaturationError::NoNodeCpus)
    );
    assert_eq!(
        saturation_line(
            "row",
            TWO_SECONDS,
            NodeCpu {
                ticks: 1,
                per_second: 0
            },
            2,
            &[1]
        ),
        Err(SaturationError::NoTicksPerSecond)
    );
}
