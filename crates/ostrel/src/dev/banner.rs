//! What a dev node prints before it listens, so that nobody mistakes it for a node that protects anything.

use ostrel_config::HostPort;

use super::settings::{ConfigSource, DevSettings};

const RULE: &str =
    "================================================================================\n";

const WARNING: &str = "\
OSTREL DEV MODE. THIS NODE IS NOT SECURE: DO NOT LET ANYONE ELSE REACH IT.
";

const WHAT_IS_OPEN: &str = "\
- Any client_id obtains an access token with no credentials, and a caller with
  no token at all is the client `dev`.
- An op that defines no authorization rule allows every call, every responder
  registration and every cancel.
- The control port accepts any bearer token, as an admin.
- A user token is read without checking its signature, its expiry or its
  issuer: whoever sends one is the user its `sub` names, or the user the
  `auth.user` issuer its `iss` names maps its claims to.
- The Backend is in memory and belongs to this process: nothing survives a
  restart, and no second node can share it.
";

/// What a dev node says when its control port is not on loopback: `{}` is the address it is on.
fn control_exposure(address: &HostPort) -> String {
    format!(
        "- THE CONTROL PORT IS OPEN TO THE NETWORK: `--control-bind` put it on\n  {address}, so whoever reaches that address is an admin of this node and\n  has its login-less UI.\n"
    )
}

/// The banner of a dev node running on `settings`: what is open, where it listens, and which sections of
/// its config file it did not read.
pub fn text(settings: &DevSettings) -> String {
    let mut banner = format!("{RULE}{WARNING}{RULE}{WHAT_IS_OPEN}");
    let listening = match &settings.exposed_control {
        Some(address) => {
            banner.push_str(&control_exposure(address));
            "- Listening on loopback only, except the control port:\n"
        }
        None => "- Listening on loopback only:\n",
    };
    banner.push_str(listening);
    let config = &settings.config;
    let addresses: Vec<(String, String)> = config
        .listeners
        .iter()
        .map(|listener| {
            (
                format!("listener `{}`", listener.name),
                listener.bind.to_string(),
            )
        })
        .chain([
            ("control".to_owned(), config.control.bind.to_string()),
            ("ops".to_owned(), config.ops.bind.to_string()),
        ])
        .collect();
    let width = addresses
        .iter()
        .map(|(label, _address)| label.len())
        .max()
        .unwrap_or_default();
    for (label, address) in &addresses {
        push(
            &mut banner,
            format_args!("    {label:<width$}  {address}\n"),
        );
    }
    match &settings.source {
        ConfigSource::BuiltIn => banner.push_str("- Config: the built-in dev config.\n"),
        ConfigSource::File(path) => {
            push(
                &mut banner,
                format_args!("- Config: the file `{}`.\n", path.display()),
            );
        }
    }
    if !settings.ignored.is_empty() {
        let ignored: Vec<String> = settings.ignored.iter().map(ToString::to_string).collect();
        push(
            &mut banner,
            format_args!(
                "- Ignored from it, so none of what they protect applies here:\n    {}\n",
                ignored.join(", ")
            ),
        );
    }
    banner.push_str(RULE);
    banner
}

fn push(banner: &mut String, text: std::fmt::Arguments<'_>) {
    banner.push_str(&std::fmt::format(text));
}

#[cfg(test)]
#[path = "banner_test.rs"]
mod banner_test;
