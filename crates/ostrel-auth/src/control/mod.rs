//! Control auth: who a control-plane request comes from, and the role it holds.

mod principal;

pub use principal::{ControlPrincipal, ControlRole};
