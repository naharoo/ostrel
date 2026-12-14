# 0285. The token request of a client over TLS verifies the endpoint against the authority the client was given

- Status: Accepted. Amended by [0349](0349-the-certificate-authority-of-a-gateway-channel-is-read-again-on-the-clients-time-and-an-unusable-file-keeps-the-one-in-use.md)
- Date: 2026-12-13

## Context

The Rust SDK's `Config.certificate_authority` "replaces the system roots" and the gateway channel used it, but the token request, made by a `reqwest` client of its own, verified the token endpoint against the system roots only. A client of a TLS listener with a private authority could open the channel and never obtain a token. The acceptance scenario "a listener with TLS serves the Rust SDK" found it.

## Decision

The token request reads `certificate_authority` and, where it is set, trusts that authority alone for the token endpoint, as the gateway channel does. Without it, both verify against the system roots.

## Consequences

A deployment with a private CA configures one file for a client and it covers both. The token request reads the file at each request, like the projected assertion file, so it picks up a rotated authority. The gateway channel reads it once, in `Connection::to`, and keeps it for the life of the client, so a client that is not restarted keeps trusting the authority it started with on the channel (`DEFERRED.md`).
