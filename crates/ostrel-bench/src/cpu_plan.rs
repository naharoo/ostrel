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
pub fn parse_cpu_list(_list: &str) -> Result<Vec<usize>, CpuListError> {
    Err(CpuListError::Empty)
}

/// The list that names `cpus` (ascending), runs written as ranges.
pub fn format_cpu_list(_cpus: &[usize]) -> String {
    String::new()
}

/// The CPUs of `nodes` nodes of `per_node` CPUs each out of `available`.
pub fn plan(
    _available: &[usize],
    _nodes: usize,
    _per_node: usize,
) -> Result<CpuPlan, CpuPlanError> {
    Err(CpuPlanError::NoNodes)
}

impl CpuPlan {
    /// The line the table's header carries about the CPUs.
    pub fn header(&self) -> String {
        String::new()
    }
}

#[cfg(test)]
#[path = "cpu_plan_test.rs"]
mod cpu_plan_test;
