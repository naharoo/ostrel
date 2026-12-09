//! Which CPUs each node of a benchmark run may use, from the CPUs the harness may use.

/// Why a list of CPUs is not one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CpuListError {
    #[error("the list of CPUs is empty")]
    Empty,
    #[error("`{piece}` in the CPU list `{list}` is not a CPU or a range of CPUs")]
    Malformed { list: String, piece: String },
    #[error("the range `{piece}` runs backwards")]
    Reversed { piece: String },
}

/// Why no CPUs can be given to the nodes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CpuPlanError {
    #[error("a run of no node has no CPUs to plan")]
    NoNodes,
    #[error("a node needs {needed} CPUs and the harness may use {available}")]
    TooFew { needed: usize, available: usize },
}

/// Why a `cpu.max` is not a quota.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QuotaError {
    #[error("`{0}` is not a CPU quota of `max` or of a quota and a period in microseconds")]
    Malformed(String),
}

/// The CPU time the container may use, as its `cpu.max` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaReading {
    Unlimited,
    Limited { quota_us: u64, period_us: u64 },
    Unreadable,
}

/// The quota the text of `cpu.max` says, or `Unreadable` for a file that is not there.
pub fn quota_reading_of(text: Option<&str>) -> Result<QuotaReading, QuotaError> {
    let Some(text) = text else {
        return Ok(QuotaReading::Unreadable);
    };
    let malformed = || QuotaError::Malformed(text.to_owned());
    let mut words = text.split_whitespace();
    let (Some(quota), Some(period), None) = (words.next(), words.next(), words.next()) else {
        return Err(malformed());
    };
    let period_us = period
        .parse::<u64>()
        .ok()
        .filter(|period| *period > 0)
        .ok_or_else(malformed)?;
    if quota == "max" {
        return Ok(QuotaReading::Unlimited);
    }
    let quota_us = quota
        .parse::<u64>()
        .ok()
        .filter(|quota| *quota > 0)
        .ok_or_else(malformed)?;
    Ok(QuotaReading::Limited {
        quota_us,
        period_us,
    })
}

/// Who runs on the same CPUs as someone else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sharing {
    None,
    LoadGenerator,
    Nodes,
}

/// The CPUs of every node and of the load generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuPlan {
    pub nodes: Vec<Vec<usize>>,
    pub load_generator: Vec<usize>,
    pub sharing: Sharing,
}

/// The CPUs a list such as `0-1,4,6-7` names, in the order written.
pub fn parse_cpu_list(list: &str) -> Result<Vec<usize>, CpuListError> {
    let trimmed = list.trim();
    if trimmed.is_empty() {
        return Err(CpuListError::Empty);
    }
    let mut cpus = Vec::new();
    for piece in trimmed.split(',') {
        let malformed = || CpuListError::Malformed {
            list: trimmed.to_owned(),
            piece: piece.to_owned(),
        };
        match piece.split_once('-') {
            None => cpus.push(
                piece
                    .parse::<usize>()
                    .map_err(|_not_a_number| malformed())?,
            ),
            Some((from, to)) => {
                let from = from.parse::<usize>().map_err(|_not_a_number| malformed())?;
                let to = to.parse::<usize>().map_err(|_not_a_number| malformed())?;
                if to < from {
                    return Err(CpuListError::Reversed {
                        piece: piece.to_owned(),
                    });
                }
                cpus.extend(from..=to);
            }
        }
    }
    Ok(cpus)
}

/// The list that names `cpus` (ascending), runs written as ranges.
pub fn format_cpu_list(cpus: &[usize]) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &cpu in cpus {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == cpu => *last = cpu,
            _else => runs.push((cpu, cpu)),
        }
    }
    runs.iter()
        .map(|&(first, last)| {
            if first == last {
                first.to_string()
            } else {
                format!("{first}-{last}")
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The CPUs of `nodes` nodes of `per_node` CPUs each out of `available`: disjoint where the machine has enough,
/// and a CPU left over for the load generator where it has more.
pub fn plan(available: &[usize], nodes: usize, per_node: usize) -> Result<CpuPlan, CpuPlanError> {
    if nodes == 0 {
        return Err(CpuPlanError::NoNodes);
    }
    if available.len() < per_node {
        return Err(CpuPlanError::TooFew {
            needed: per_node,
            available: available.len(),
        });
    }
    let wanted = nodes * per_node;
    let node_cpus = (0..nodes)
        .map(|node| {
            let mut cpus: Vec<usize> = (0..per_node)
                .filter_map(|offset| available.get((node * per_node + offset) % available.len()))
                .copied()
                .collect();
            cpus.sort_unstable();
            cpus
        })
        .collect();
    let (load_generator, sharing) = match available.get(wanted..) {
        Some(rest) if !rest.is_empty() => (rest.to_vec(), Sharing::None),
        Some(_) => (available.to_vec(), Sharing::LoadGenerator),
        None => (available.to_vec(), Sharing::Nodes),
    };
    Ok(CpuPlan {
        nodes: node_cpus,
        load_generator,
        sharing,
    })
}

impl CpuPlan {
    /// How many distinct CPUs the nodes and the load generator use together.
    fn cpus_used(&self) -> usize {
        let mut cpus: Vec<usize> = self
            .nodes
            .iter()
            .flatten()
            .chain(&self.load_generator)
            .copied()
            .collect();
        cpus.sort_unstable();
        cpus.dedup();
        cpus.len()
    }

    /// What the header must add where the container's CPU quota is not known to cover the CPUs of the plan.
    pub fn quota_note(&self, quota: &QuotaReading) -> Option<String> {
        let used = self.cpus_used();
        match quota {
            QuotaReading::Unlimited => None,
            QuotaReading::Unreadable => Some(
                "the CPU quota of the container could not be read (no cpu.max): the CPUs may be limited by time as well as by affinity"
                    .to_owned(),
            ),
            QuotaReading::Limited {
                quota_us,
                period_us,
            } => {
                let used_us = u64::try_from(used).ok()?.checked_mul(*period_us)?;
                (*quota_us < used_us).then(|| {
                    format!(
                        "the CPU quota of the container (cpu.max {quota_us} {period_us}) is below the {used} CPUs the plan uses: the nodes and the load generator are limited by time together, whatever their affinity"
                    )
                })
            }
        }
    }

    /// The line the table's header carries about the CPUs.
    pub fn header(&self) -> String {
        let nodes = self
            .nodes
            .iter()
            .enumerate()
            .map(|(index, cpus)| format!("node {index} on {}", format_cpu_list(cpus)))
            .collect::<Vec<_>>()
            .join(", ");
        let generator = format_cpu_list(&self.load_generator);
        let note = match self.sharing {
            Sharing::None => "no CPU is shared".to_owned(),
            Sharing::LoadGenerator => {
                "the load generator shares the CPUs of the nodes: the machine has no CPU left over"
                    .to_owned()
            }
            Sharing::Nodes => format!(
                "the nodes share CPUs with each other and with the load generator: the machine has {} CPUs for {} nodes of {} CPUs",
                self.load_generator.len(),
                self.nodes.len(),
                self.nodes.first().map_or(0, Vec::len)
            ),
        };
        format!("cpu affinity: {nodes}, load generator on {generator} ({note})")
    }
}

#[cfg(test)]
#[path = "cpu_plan_test.rs"]
mod cpu_plan_test;
