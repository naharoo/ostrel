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
        Some(public_url) => report.http_url("control.public_url", public_url),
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
    if control_auth.ui.is_none() {
        required_by_the_ui(report, "auth.control.ui");
    }
}

#[cfg(test)]
#[path = "control_test.rs"]
mod control_test;
