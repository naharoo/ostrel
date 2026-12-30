use super::{OPERATOR_BY_PREFIX, Report, UniqueNames, Violation, ViolationKind};
use crate::{AuthConfig, ClientAuthConfig, ControlAuthConfig, PrivateKeyJwtMethod, TokenIssuer};

pub(super) fn check(auth: &AuthConfig, report: &mut Report) {
    if auth.token_cache.capacity > MAX_TOKEN_CACHE_CAPACITY {
        report.push(
            "auth.token_cache.capacity",
            ViolationKind::TooLarge {
                limit: u64::from(MAX_TOKEN_CACHE_CAPACITY),
            },
        );
    }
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

/// The most verified tokens a node keeps.
pub const MAX_TOKEN_CACHE_CAPACITY: u32 = 1_000_000;

/// The finest steady rate a node spaces: one request a microsecond, the resolution of the time it reads.
pub const MAX_TOKEN_RATE_PER_SECOND: u32 = 1_000_000;

/// The most requests the token endpoint admits at one instant, whatever the rate.
pub const MAX_TOKEN_BURST: u32 = 10_000;

/// How many seconds of the steady rate the burst may hold at most.
pub const MAX_TOKEN_BURST_SECONDS: u32 = 60;

/// The rules of the token endpoint's rate and burst, which validation and the limiter's constructor share so
/// that no path builds a limit that admits everything.
pub fn token_limit_violations(rate_per_second: u32, burst: u32) -> Vec<Violation> {
    let mut report = Report::default();
    report.positive("auth.client.token_rate_per_second", rate_per_second);
    if rate_per_second > MAX_TOKEN_RATE_PER_SECOND {
        report.push(
            "auth.client.token_rate_per_second",
            ViolationKind::TooLarge {
                limit: u64::from(MAX_TOKEN_RATE_PER_SECOND),
            },
        );
    }
    report.positive("auth.client.token_burst", burst);
    let burst_ceiling = if rate_per_second == 0 {
        MAX_TOKEN_BURST
    } else {
        rate_per_second
            .saturating_mul(MAX_TOKEN_BURST_SECONDS)
            .min(MAX_TOKEN_BURST)
    };
    if burst > burst_ceiling {
        report.push(
            "auth.client.token_burst",
            ViolationKind::TooLarge {
                limit: u64::from(burst_ceiling),
            },
        );
    }
    report.0
}

fn check_client(client: &ClientAuthConfig, report: &mut Report) {
    report.0.extend(token_limit_violations(
        client.token_rate_per_second,
        client.token_burst,
    ));
    report.no_credentials("auth.client.issuer", &client.issuer);
    report.no_credentials_if_set("auth.client.token_endpoint", client.token_endpoint.as_ref());
    let mut federation_names = UniqueNames::default();
    for (index, entry) in client.federation.iter().enumerate() {
        report.no_credentials(
            format!("auth.client.federation[{index}].issuer"),
            &entry.issuer,
        );
        report.no_credentials_if_set(
            format!("auth.client.federation[{index}].jwks_uri"),
            entry.jwks_uri.as_ref(),
        );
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
        if entry.id.starts_with(OPERATOR_BY_PREFIX) {
            report.push(
                format!("{key}.id"),
                ViolationKind::ReservedPrefix {
                    prefix: OPERATOR_BY_PREFIX,
                },
            );
        }
        if let Some(PrivateKeyJwtMethod::JwksUri(jwks_uri)) = &entry.methods.private_key_jwt {
            report.no_credentials(format!("{key}.methods.private_key_jwt.jwks_uri"), jwks_uri);
        }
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
    if let Some(audience) = control.cli.as_ref().and_then(|cli| cli.audience.as_deref()) {
        report.non_empty("auth.control.cli.audience", audience);
    }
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
        report.no_credentials(format!("{key}[{index}].issuer"), &issuer.issuer);
        report.no_credentials_if_set(format!("{key}[{index}].jwks_uri"), issuer.jwks_uri.as_ref());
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
