//! Which component a window of calls kept busiest: the node against each shard's engine thread.

use std::time::Duration;

use crate::window_lines::NodeCpu;

/// Why a window's saturation cannot be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SaturationError {
    #[error("the window took no time: a share of what a component can use cannot be told")]
    NoWindow,
    #[error("the node has no CPUs to be busy")]
    NoNodeCpus,
    #[error("the machine counts no ticks in a second: CPU time cannot be told in microseconds")]
    NoTicksPerSecond,
}

/// The CPU the node's process used and the CPU of each shard's server process, over a window that took `took`, as the
/// share each had of what it can use: the node of its `node_cpus` CPUs, a shard of the one CPU its engine thread is.
/// The busiest is the one with the highest share, the node on a tie.
///
/// # Errors
///
/// A window that took no time, a node with no CPUs, or a machine that counts no ticks in a second.
pub fn saturation_line(
    row: &str,
    took: Duration,
    node: NodeCpu,
    node_cpus: usize,
    shard_cpu_micros: &[u64],
) -> Result<String, SaturationError> {
    let window = took.as_micros();
    if window == 0 {
        return Err(SaturationError::NoWindow);
    }
    if node_cpus == 0 {
        return Err(SaturationError::NoNodeCpus);
    }
    if node.per_second == 0 {
        return Err(SaturationError::NoTicksPerSecond);
    }
    let node_micros = u128::from(node.ticks) * 1_000_000 / u128::from(node.per_second);
    let node_share = node_micros * 1_000 / (window * node_cpus as u128);
    let mut parts = vec![format!(
        "saturation over {row}: node {} of {node_cpus} CPUs",
        percent(node_share)
    )];
    let mut busiest = ("node".to_owned(), node_share);
    for (index, micros) in shard_cpu_micros.iter().enumerate() {
        let share = u128::from(*micros) * 1_000 / window;
        parts.push(format!("shard {index} {} of 1 CPU", percent(share)));
        if share > busiest.1 {
            busiest = (format!("shard {index}"), share);
        }
    }
    parts.push(format!("busiest: {} ({})", busiest.0, percent(busiest.1)));
    let line = parts.join("; ");
    Ok(line)
}

fn percent(permille: u128) -> String {
    format!("{}.{}%", permille / 10, permille % 10)
}

#[cfg(test)]
#[path = "saturation_test.rs"]
mod saturation_test;
