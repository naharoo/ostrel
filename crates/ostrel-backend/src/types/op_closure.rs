use ostrel_values::NodeId;

/// Who closed ops to admission: one deletion of their contract. Only the owner of a closure reopens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosureOwner(String);

impl ClosureOwner {
    pub fn of_deletion(router: &NodeId) -> Self {
        Self(router.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What closing ops to admission found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpsClosing {
    /// Every op is closed to admission for the closer, until its lease passes.
    Closed,
    /// Another owner's closure of one of the ops is within its lease: nothing was changed.
    Occupied,
}
