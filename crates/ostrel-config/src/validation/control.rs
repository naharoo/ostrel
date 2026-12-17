use super::{Condition, Report, UserTokens, ViolationKind};
use crate::ClusterConfig;

fn required_by_the_ui(report: &mut Report, key: &str) {
    report.push(
        key,
        ViolationKind::Required {
            when: Condition::UiEnabled,
        },
    );
}

/// A node that has people sign in needs the address the issuer sends them back to, the key of its session
/// cookie and the login of its UI, where it serves the UI and asks a token of its control port; a dev node,
/// which reads user tokens unverified and asks no sign-in, needs none, and a config with no control auth serves
/// no control port at all.
pub(super) fn check(config: &ClusterConfig, user_tokens: UserTokens, report: &mut Report) {
    let control = &config.control;
    let people_sign_in = control.ui.enabled && user_tokens == UserTokens::VerifiedByIssuers;
    match &control.public_url {
        Some(public_url) => {
            report.http_url("control.public_url", public_url);
            if people_sign_in && is_plain_http_off_this_machine(public_url) {
                report.push("control.public_url", ViolationKind::PlainHttpOffThisMachine);
            }
        }
        None if people_sign_in && config.auth.control.is_some() => {
            required_by_the_ui(report, "control.public_url");
        }
        None => {}
    }
    let Some(control_auth) = &config.auth.control else {
        return;
    };
    if !people_sign_in {
        return;
    }
    if control.session.cookie_key.is_none() {
        required_by_the_ui(report, "control.session.cookie_key");
    }
    match &control_auth.ui {
        None => required_by_the_ui(report, "auth.control.ui"),
        Some(ui) if !redirect_path_is_servable(&ui.redirect_path) => {
            report.push(
                "auth.control.ui.redirect_path",
                ViolationKind::UnservableRedirectPath,
            );
        }
        Some(_) => {}
    }
}

/// The pages and actions the UI serves at one fixed path each, which a sign-in callback cannot take.
const UI_FIXED_PATHS: [&str; 20] = [
    "/ui/",
    "/ui/signin",
    "/ui/auth/login",
    "/ui/logout",
    "/ui/calls",
    "/ui/calls/cancel",
    "/ui/ops",
    "/ui/registrations",
    "/ui/contracts",
    "/ui/contracts/check",
    "/ui/dedup",
    "/ui/clients",
    "/ui/nodes",
    "/ui/config",
    "/ui/audit",
    "/ui/assets",
    "/ui/calls/",
    "/ui/ops/",
    "/ui/contracts/",
    "/ui/registrations/",
];

/// Whether `path` can be the sign-in callback of the UI: under `/ui/`, printable, with no character a route
/// pattern or a URL gives a meaning to, and not a path the UI serves already.
pub fn redirect_path_is_servable(path: &str) -> bool {
    let printable = path.bytes().all(|byte| {
        (0x21..=0x7e).contains(&byte) && !matches!(byte, b'?' | b'#' | b'{' | b'}' | b'*')
    });
    path.starts_with("/ui/")
        && printable
        && !path.starts_with("/ui/assets/")
        && !UI_FIXED_PATHS.contains(&path.trim_end_matches('/'))
        && !UI_FIXED_PATHS.contains(&path)
}

fn is_plain_http_off_this_machine(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    let on_this_machine = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    !on_this_machine
}

#[cfg(test)]
#[path = "control_test.rs"]
mod control_test;
