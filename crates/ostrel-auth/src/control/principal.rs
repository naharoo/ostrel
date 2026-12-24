use std::fmt;

use crate::cel::Attributes;

/// A control-plane principal: an operator, a CI job or a tool, as a control-plane request names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlPrincipal {
    /// Recorded as the revision's `pushed_by`.
    pub subject: String,
    /// The `control` attributes `registry.ownership` rules are evaluated over.
    pub control: Attributes,
    /// The role `auth.control.roles` gives the principal; none for a token that is valid and matches no role.
    pub role: Option<ControlRole>,
}

impl ControlPrincipal {
    /// Whether the principal holds a role that does what `required` allows.
    pub fn holds(&self, required: ControlRole) -> bool {
        self.role.is_some_and(|held| held.holds(required))
    }
}

/// A control-plane role, resolved by the control plane from `auth.control.roles`. The roles are ordered by
/// privilege: viewer, then operator, then admin, each holding every role before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ControlRole {
    Viewer,
    Operator,
    Admin,
}

impl ControlRole {
    /// Whether a principal of this role may do what `required` allows.
    pub fn holds(self, required: Self) -> bool {
        self >= required
    }

    /// The role's key under `auth.control.roles`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Operator => "operator",
            Self::Admin => "admin",
        }
    }
}

impl fmt::Display for ControlRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
#[path = "principal_test.rs"]
mod principal_test;
