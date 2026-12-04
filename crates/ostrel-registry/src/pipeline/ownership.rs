use std::time::SystemTime;

use ostrel_auth::cel::{CelCompiler, CelEnvironment, CompileError, CompiledExpression, Variables};
use ostrel_config::OwnershipRule;

use super::{ControlPrincipal, ControlRole, PushMode};

/// The compiled `registry.ownership` rules: who may check and push the contracts under each package prefix.
pub struct Ownership {
    rules: Vec<CompiledRule>,
}

struct CompiledRule {
    prefix: String,
    allow: CompiledExpression<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("registry.ownership[{index}].allow does not compile: {source}")]
pub struct OwnershipRuleError {
    pub index: usize,
    #[source]
    pub source: CompileError,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OwnershipError {
    #[error("{subject} is not an admin, and only an admin may force a push")]
    ForceRequiresAdmin { subject: String },
    #[error("no registry.ownership prefix matches {package}, so only an admin may push it")]
    AdminOnly { package: String },
    /// The rule denied, or failed to evaluate, which denies.
    #[error("the registry.ownership rule of prefix `{prefix}` does not allow pushing {package}")]
    NotOwner { package: String, prefix: String },
}

impl Ownership {
    #[expect(
        clippy::result_large_err,
        reason = "the refusal names the CEL error that caused it"
    )]
    pub fn compile(rules: &[OwnershipRule], cel: &CelCompiler) -> Result<Self, OwnershipRuleError> {
        let rules = rules
            .iter()
            .enumerate()
            .map(|(index, rule)| {
                cel.compile_config_expression(
                    CelEnvironment::RegistryOwnership,
                    rule.allow.as_str(),
                )
                .map(|allow| CompiledRule {
                    prefix: rule.prefix.clone(),
                    allow,
                })
                .map_err(|source| OwnershipRuleError { index, source })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { rules })
    }

    /// Whether `principal` may push `package`: an admin always may, and only an admin may force; anyone else
    /// needs the `allow` of the longest prefix `package` starts with, and no matching prefix leaves the package
    /// to admins.
    pub fn authorize(
        &self,
        principal: &ControlPrincipal,
        package: &str,
        mode: PushMode,
        now: SystemTime,
    ) -> Result<(), OwnershipError> {
        let admin = principal.role == ControlRole::Admin;
        if admin {
            return Ok(());
        }
        if mode == PushMode::Force {
            return Err(OwnershipError::ForceRequiresAdmin {
                subject: principal.subject.clone(),
            });
        }
        let Some(rule) = self
            .rules
            .iter()
            .filter(|rule| package.starts_with(&rule.prefix))
            .max_by_key(|rule| rule.prefix.len())
        else {
            return Err(OwnershipError::AdminOnly {
                package: package.to_owned(),
            });
        };
        let variables = Variables::Control {
            control: &principal.control,
            now,
        };
        match rule.allow.evaluate(&variables) {
            Ok(true) => Ok(()),
            Ok(false) => Err(not_owner(package, rule)),
            Err(error) => {
                tracing::warn!(%error, prefix = %rule.prefix, "a registry.ownership rule failed to evaluate, which denies");
                Err(not_owner(package, rule))
            }
        }
    }
}

fn not_owner(package: &str, rule: &CompiledRule) -> OwnershipError {
    OwnershipError::NotOwner {
        package: package.to_owned(),
        prefix: rule.prefix.clone(),
    }
}

#[cfg(test)]
#[path = "ownership_test.rs"]
mod ownership_test;
