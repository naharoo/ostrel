//! Control auth: who a control-plane request comes from, and the role it holds.

mod auth;
mod principal;
mod roles;
mod session;
mod ui_login;

pub use auth::{ControlAuth, ControlAuthError};
pub use principal::{ControlPrincipal, ControlRole};
pub use roles::{ControlRoleError, ControlRoleRules};
pub use session::{PendingLogin, Session, SessionError, SessionKey, SessionKeyError};
pub use ui_login::{
    Begun, BeginError, CallbackQuery, CallbackRefused, DiscoveryError, Endpoints, ExchangeError,
    UiLoginClient, UiLoginSettings, accept_callback, begin, check_nonce, code_challenge,
    require_secure, return_path,
};
