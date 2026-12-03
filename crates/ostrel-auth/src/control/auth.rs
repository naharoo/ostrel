use std::time::SystemTime;

use ostrel_config::ControlRoles;

use super::roles::{ControlRoleError, ControlRoleRules};
use super::{ControlPrincipal, ControlRole};
use crate::cel::{AttributeValue, CelCompiler};
use crate::token_issuers::{BearerToken, IssuedTokenError, TokenIssuers};

/// The attribute naming a control principal.
const SUBJECT_ATTRIBUTE: &str = "subject";

/// Control auth: verifies the bearer tokens of the control issuers and resolves the principal's role.
pub struct ControlAuth {
    issuers: TokenIssuers,
    roles: ControlRoleRules,
}

/// Why a control-plane request is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ControlAuthError {
    #[error("the bearer token is not valid: {0}")]
    Token(#[from] IssuedTokenError),
    #[error("the bearer token maps to no string `subject` attribute")]
    MissingSubject,
    /// The token is valid, but grants no control role.
    #[error("{subject} holds no control role")]
    NoRole { subject: String },
}

impl ControlAuth {
    pub fn new(
        issuers: TokenIssuers,
        roles: &ControlRoles,
        cel: &CelCompiler,
    ) -> Result<Self, ControlRoleError> {
        Ok(Self {
            issuers,
            roles: ControlRoleRules::compile(roles, cel)?,
        })
    }

    pub async fn authenticate(
        &self,
        token: &BearerToken,
        now: SystemTime,
    ) -> Result<ControlPrincipal, ControlAuthError> {
        let control = self.issuers.verify(token, now).await?;
        let Some(AttributeValue::String(subject)) = control.get(SUBJECT_ATTRIBUTE).cloned() else {
            return Err(ControlAuthError::MissingSubject);
        };
        let role: ControlRole =
            self.roles
                .resolve(&control, now)
                .ok_or_else(|| ControlAuthError::NoRole {
                    subject: subject.clone(),
                })?;
        Ok(ControlPrincipal {
            subject,
            control,
            role,
        })
    }
}

#[cfg(test)]
#[path = "auth_test.rs"]
mod auth_test;
