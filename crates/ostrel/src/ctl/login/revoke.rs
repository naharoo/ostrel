//! `ostrel ctl logout`: the refresh token is revoked at the issuer (RFC 7009), and the login is forgotten whatever
//! comes of that.

use super::{LoginError, Provider, client, configure, named_by, redirect_host, secure};
use crate::credentials::Credential;
use crate::terminal;

/// What came of asking the issuer to revoke a login.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Revocation {
    /// The issuer revoked the refresh token.
    Revoked,
    /// The login holds no refresh token, the long-lived part, so there is nothing to ask.
    NothingToRevoke,
    /// The issuer names no revocation endpoint, so it cannot be asked.
    NotOffered { issuer: String },
}

fn not_revoked(server: &str, reason: impl Into<String>) -> LoginError {
    LoginError::NotRevoked {
        server: server.to_owned(),
        reason: reason.into(),
    }
}

/// Revokes the refresh token of `login` at the issuer that issued it. A failure is the reason the token was not
/// revoked, in the words of what failed.
pub(crate) async fn revoke(
    server: &str,
    allow_plain_http: bool,
    login: &Credential,
) -> Result<Revocation, LoginError> {
    let Some(refresh) = &login.refresh else {
        return Ok(Revocation::NothingToRevoke);
    };
    let http = client();
    let named = named_by(&http, server, allow_plain_http)
        .await
        .map_err(|failed| not_revoked(server, failed.to_string()))?;
    if named.issuer != login.issuer {
        return Err(not_revoked(
            server,
            format!(
                "the server names `{}`, not `{}` that issued the login",
                terminal::safe(&named.issuer),
                terminal::safe(&login.issuer)
            ),
        ));
    }
    let provider = configure(
        &http,
        named.issuer,
        named.client_id,
        named.scope,
        named.audience,
        allow_plain_http,
    )
    .await
    .map_err(|failed| not_revoked(server, failed.to_string()))?;
    let Provider {
        issuer,
        client_id,
        revocation_endpoint,
        ..
    } = provider;
    let Some(endpoint) = revocation_endpoint else {
        return Ok(Revocation::NotOffered { issuer });
    };
    secure(&endpoint, allow_plain_http)
        .map_err(|failed| not_revoked(server, failed.to_string()))?;
    let answered = http
        .post(&endpoint)
        .form(&[
            ("token", refresh.secret()),
            ("token_type_hint", "refresh_token"),
            ("client_id", client_id.as_str()),
        ])
        .send()
        .await
        .map_err(|_unreachable| {
            not_revoked(
                server,
                format!(
                    "the issuer at `{}` cannot be reached",
                    terminal::safe(&endpoint)
                ),
            )
        })?;
    if answered.status().is_redirection()
        && let Some(host) = redirect_host(&endpoint, answered.headers())
    {
        return Err(not_revoked(
            server,
            format!(
                "the issuer redirects to `{}`: a redirect is not followed",
                terminal::safe(&host)
            ),
        ));
    }
    if answered.status().is_success() {
        Ok(Revocation::Revoked)
    } else {
        Err(not_revoked(
            server,
            format!("the issuer answered {}", answered.status().as_u16()),
        ))
    }
}
