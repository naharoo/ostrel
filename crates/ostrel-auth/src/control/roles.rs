use std::time::SystemTime;

use ostrel_config::{CelExpression, ControlRoles};

use super::ControlRole;
use crate::cel::{
    Attributes, CelCompiler, CelEnvironment, CompileError, CompiledExpression, Variables,
};

/// The compiled `auth.control.roles`. A role contains the ones below it (admin, operator, viewer), so a principal
/// holds the highest role whose expression holds.
pub struct ControlRoleRules {
    /// Highest role first.
    roles: Vec<(ControlRole, CompiledExpression<bool>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("auth.control.roles.{role} does not compile: {source}")]
pub struct ControlRoleError {
    pub role: ControlRole,
    #[source]
    pub source: CompileError,
}

impl ControlRoleRules {
    /// A role without an expression is held by nobody.
    pub fn compile(roles: &ControlRoles, cel: &CelCompiler) -> Result<Self, ControlRoleError> {
        let highest_first: [(ControlRole, &Option<CelExpression>); 3] = [
            (ControlRole::Admin, &roles.admin),
            (ControlRole::Operator, &roles.operator),
            (ControlRole::Viewer, &roles.viewer),
        ];
        let roles = highest_first
            .into_iter()
            .filter_map(|(role, expression)| {
                expression.as_ref().map(|expression| (role, expression))
            })
            .map(|(role, expression)| {
                cel.compile_config_expression(CelEnvironment::ControlRole, expression.as_str())
                    .map(|compiled| (role, compiled))
                    .map_err(|source| ControlRoleError { role, source })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { roles })
    }

    /// The highest role whose expression holds for `control`; an expression that fails to evaluate does not hold.
    pub fn resolve(&self, control: &Attributes, now: SystemTime) -> Option<ControlRole> {
        let variables = Variables::Control { control, now };
        self.roles
            .iter()
            .find(|(_, expression)| expression.evaluate(&variables) == Ok(true))
            .map(|(role, _)| *role)
    }
}

#[cfg(test)]
#[path = "roles_test.rs"]
mod roles_test;
