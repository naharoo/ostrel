use ostrel_config::AuthzDefaults;

use super::rule::{CallRule, CancelRule, ServeRule};
use crate::cel::{CelCompiler, CompileError};

/// The `auth.authz` defaults, compiled at config load; they apply to every op whose contract sets no rule of its own.
#[derive(Debug, Clone)]
pub struct AuthzDefaultRules {
    call: CallRule,
    serve: ServeRule,
    cancel: CancelRule,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthzDefaultsError {
    #[error("auth.authz.default_call: {0}")]
    Call(CompileError),
    #[error("auth.authz.default_serve: {0}")]
    Serve(CompileError),
    #[error("auth.authz.default_cancel: {0}")]
    Cancel(CompileError),
}

impl AuthzDefaultRules {
    pub fn compile(
        compiler: &CelCompiler,
        defaults: &AuthzDefaults,
    ) -> Result<Self, AuthzDefaultsError> {
        Ok(Self {
            call: CallRule::compile_config(compiler, &defaults.default_call)
                .map_err(AuthzDefaultsError::Call)?,
            serve: ServeRule::compile_config(compiler, &defaults.default_serve)
                .map_err(AuthzDefaultsError::Serve)?,
            cancel: CancelRule::compile_config(compiler, &defaults.default_cancel)
                .map_err(AuthzDefaultsError::Cancel)?,
        })
    }

    pub fn call(&self) -> &CallRule {
        &self.call
    }

    pub fn serve(&self) -> &ServeRule {
        &self.serve
    }

    pub fn cancel(&self) -> &CancelRule {
        &self.cancel
    }
}

#[cfg(test)]
#[path = "defaults_test.rs"]
mod defaults_test;
