use std::sync::Arc;
use std::time::SystemTime;

use ostrel_config::ControlRoles;

use super::roles::{ControlRoleError, ControlRoleRules};
use super::{ControlPrincipal, ControlRole};
use crate::cel::{AttributeValue, Attributes, CelCompiler};
use crate::client::JwksCache;
use crate::token_issuers::{BearerToken, IdToken, IssuedTokenError, TokenIssuers};

/// The attribute naming a control principal.
const SUBJECT_ATTRIBUTE: &str = "subject";

/// Control auth: verifies the bearer tokens of the control issuers and resolves the principal's role.
pub struct ControlAuth {
    who: Who,
}

enum Who {
    Issuers {
        issuers: TokenIssuers,
        roles: ControlRoleRules,
    },
    Anyone,
}

/// The subject of the principal an open control auth makes of every bearer token.
const OPEN_SUBJECT: &str = "dev";

/// Why a control-plane request is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ControlAuthError {
    #[error("the bearer token is not valid: {0}")]
    Token(#[from] IssuedTokenError),
    #[error("the bearer token maps to no string `subject` attribute")]
    MissingSubject,
    /// The session's attributes give no control role.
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
            who: Who::Issuers {
                issuers,
                roles: ControlRoleRules::compile(roles, cel)?,
            },
        })
    }

    /// A control auth that verifies nothing: every bearer token is an admin named `dev`.
    ///
    /// Nothing but a node that is meant to have no control auth may be given this.
    pub fn open_to_anyone() -> Self {
        Self { who: Who::Anyone }
    }

    /// Whether a request needs no bearer token: an open control auth admits every request as an admin.
    pub fn asks_no_token(&self) -> bool {
        matches!(self.who, Who::Anyone)
    }

    /// The key-set caches of the control issuers, named by the issuer, for a warm-up.
    pub fn warmup_targets(&self) -> Vec<(String, Arc<JwksCache>)> {
        match &self.who {
            Who::Issuers { issuers, .. } => issuers.warmup_targets(),
            Who::Anyone => Vec::new(),
        }
    }

    pub async fn authenticate(
        &self,
        token: &BearerToken,
        now: SystemTime,
    ) -> Result<ControlPrincipal, ControlAuthError> {
        let Who::Issuers { issuers, roles } = &self.who else {
            return Ok(Self::open_principal());
        };
        let control = issuers.verify(token, now).await?;
        Self::principal(roles, control, now)
    }

    /// The principal a session of stored `control` attributes is now, with the role it holds: the roles are
    /// evaluated again, so a change of `auth.control.roles` reaches a session that began before it. A session
    /// needs a role, which a bearer token does not.
    pub fn principal_of(
        &self,
        control: &Attributes,
        now: SystemTime,
    ) -> Result<(ControlPrincipal, ControlRole), ControlAuthError> {
        let Who::Issuers { roles, .. } = &self.who else {
            return Ok((Self::open_principal(), ControlRole::Admin));
        };
        let principal = Self::principal(roles, control.clone(), now)?;
        let Some(role) = principal.role else {
            return Err(ControlAuthError::NoRole {
                subject: principal.subject,
            });
        };
        Ok((principal, role))
    }

    /// Verifies the ID token of a UI login, issued by the control issuer named `issuer_name` to `audience`.
    pub async fn verify_id_token(
        &self,
        issuer_name: &str,
        token: &BearerToken,
        audience: &str,
        now: SystemTime,
    ) -> Result<IdToken, ControlAuthError> {
        let Who::Issuers { issuers, .. } = &self.who else {
            return Err(ControlAuthError::Token(IssuedTokenError::UnknownIssuer {
                issuer: issuer_name.to_owned(),
            }));
        };
        Ok(issuers
            .verify_id_token(issuer_name, token, audience, now)
            .await?)
    }

    fn open_principal() -> ControlPrincipal {
        ControlPrincipal {
            subject: OPEN_SUBJECT.to_owned(),
            control: Attributes::default(),
            role: Some(ControlRole::Admin),
        }
    }

    fn principal(
        roles: &ControlRoleRules,
        control: Attributes,
        now: SystemTime,
    ) -> Result<ControlPrincipal, ControlAuthError> {
        let Some(AttributeValue::String(subject)) = control.get(SUBJECT_ATTRIBUTE).cloned() else {
            return Err(ControlAuthError::MissingSubject);
        };
        let role = roles.resolve(&control, now);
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
