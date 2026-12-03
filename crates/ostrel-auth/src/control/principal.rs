use crate::cel::Attributes;

/// A control-plane principal: an operator, a CI job or a tool, as a control-plane request names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlPrincipal {
    /// Recorded as the revision's `pushed_by`.
    pub subject: String,
    /// The `control` attributes `registry.ownership` rules are evaluated over.
    pub control: Attributes,
    pub role: ControlRole,
}

/// A control-plane role, resolved by the control plane from `auth.control.roles`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlRole {
    Viewer,
    Operator,
    Admin,
}

#[cfg(test)]
#[path = "principal_test.rs"]
mod principal_test;
