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
