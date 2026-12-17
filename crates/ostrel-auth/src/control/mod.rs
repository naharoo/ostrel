//! Control auth: who a control-plane request comes from, and the role it holds.

mod auth;
mod principal;
mod roles;
mod session;
mod ui_login;

pub use auth::{ControlAuth, ControlAuthError};
pub use principal::{ControlPrincipal, ControlRole};
pub use roles::{ControlRoleError, ControlRoleRules};
