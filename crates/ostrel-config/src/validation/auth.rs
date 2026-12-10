use super::{Report, UniqueNames, ViolationKind};
use crate::{AuthConfig, ClientAuthConfig, ControlAuthConfig, TokenIssuer};

pub(super) fn check(auth: &AuthConfig, report: &mut Report) {
    if let Some(client) = &auth.client {
        check_client(client, report);
    }
    if let Some(user) = &auth.user {
        check_issuer_names("auth.user.issuers", &user.issuers, report);
    }
    if let Some(control) = &auth.control {
        check_control(control, report);
    }
}

/// The finest steady rate a node spaces: one request a microsecond, the resolution of the time it reads.
const MAX_TOKEN_RATE_PER_SECOND: u32 = 1_000_000;

fn check_client(client: &ClientAuthConfig, report: &mut Report) {
    report.positive(
        "auth.client.token_rate_per_second",
        client.token_rate_per_second,
    );
    if client.token_rate_per_second > MAX_TOKEN_RATE_PER_SECOND {
        report.push(
            "auth.client.token_rate_per_second",
            ViolationKind::TooLarge {
                limit: u64::from(MAX_TOKEN_RATE_PER_SECOND),
            },
        );
    }
    report.positive("auth.client.token_burst", client.token_burst);
    let mut federation_names = UniqueNames::default();
    for (index, entry) in client.federation.iter().enumerate() {
        federation_names.check(
            report,
            format!("auth.client.federation[{index}].name"),
            &entry.name,
        );
    }
    let mut client_ids = UniqueNames::default();
    for (index, entry) in client.clients.iter().enumerate() {
        let key = format!("auth.client.clients[{index}]");
        client_ids.check(report, format!("{key}.id"), &entry.id);
        for (position, name) in entry.methods.federation.iter().enumerate() {
            if !federation_names.contains(name) {
                report.push(
                    format!("{key}.methods.federation[{position}]"),
                    unknown_reference(name, "auth.client.federation"),
                );
            }
        }
    }
}

fn check_control(control: &ControlAuthConfig, report: &mut Report) {
    let issuers = check_issuer_names("auth.control.issuers", &control.issuers, report);
    let logins = [
        (
            "auth.control.ui.issuer",
            control.ui.as_ref().map(|ui| &ui.issuer),
        ),
        (
            "auth.control.cli.issuer",
            control.cli.as_ref().map(|cli| &cli.issuer),
        ),
    ];
    for (key, issuer) in logins {
        if let Some(issuer) = issuer
            && !issuers.contains(issuer)
        {
            report.push(key, unknown_reference(issuer, "auth.control.issuers"));
        }
    }
}

fn check_issuer_names<'a>(
    key: &str,
    issuers: &'a [TokenIssuer],
    report: &mut Report,
) -> UniqueNames<'a> {
    let mut names = UniqueNames::default();
    for (index, issuer) in issuers.iter().enumerate() {
        names.check(report, format!("{key}[{index}].name"), &issuer.name);
    }
    names
}

fn unknown_reference(name: &str, target: &'static str) -> ViolationKind {
    ViolationKind::UnknownReference {
        name: name.to_owned(),
        target,
    }
}

#[cfg(test)]
#[path = "auth_test.rs"]
mod auth_test;
