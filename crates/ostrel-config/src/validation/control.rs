use super::{Condition, Report, ViolationKind};
use crate::ControlConfig;

pub(super) fn check(control: &ControlConfig, report: &mut Report) {
    match &control.public_url {
        Some(public_url) => report.http_url("control.public_url", public_url),
        None if control.ui.enabled => report.push(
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
