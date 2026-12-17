use super::{Condition, Report, UserTokens, ViolationKind};
use crate::ControlConfig;

/// A node that has people sign in needs the address the issuer sends them back to; a dev node, which reads user
/// tokens unverified and asks no sign-in, needs none.
pub(super) fn check(control: &ControlConfig, user_tokens: UserTokens, report: &mut Report) {
    match &control.public_url {
        Some(public_url) => report.http_url("control.public_url", public_url),
        None if control.ui.enabled && user_tokens == UserTokens::VerifiedByIssuers => report.push(
            "control.public_url",
            ViolationKind::Required {
                when: Condition::UiEnabled,
            },
        ),
        None => {}
    }
}

#[cfg(test)]
#[path = "control_test.rs"]
mod control_test;
