# 0349. The certificate authority of a gateway channel is read again on the client's time, and an unusable file keeps the one in use

- Status: Accepted. Amends [0285](0285-the-token-request-of-a-client-over-tls-verifies-the-endpoint-against-the-authority-the-client-was-given.md)
- Date: 2026-12-14

## Context

A client built with `certificate_authority` read the file once when it was built and the channel kept it for the life of the client; only the token request read the file at each request ([0285](0285-the-token-request-of-a-client-over-tls-verifies-the-endpoint-against-the-authority-the-client-was-given.md)). A rotated private authority needed a restart of the client. Decision 14 of milestone M5 has it reloaded.

## Decision

A connection verified against a named authority reads the file every `AUTHORITY_RELOAD_INTERVAL` (30 s) on the client's `Time` (the wait `sdk-authority-reload`), for as long as the rpcs of the client live. The channel the rpcs start on sits behind a lock taken only to clone it; a file whose contents changed and that holds a certificate replaces the channel, so the rpcs that start afterwards trust the new authority, and rpcs and streams already open finish on the channel they started on. A file that cannot be read or holds no certificate leaves the channel in use and says so at warn, once for each distinct fault. A file with no PEM certificate is also refused at the start (`AuthorityUnusable`), where before it failed at the first handshake. A connection to a plaintext endpoint or against the system roots polls nothing.

## Consequences

- `rustls` becomes a dependency of the SDK (it is already compiled in through tonic) to parse the PEM.
- A connection the gateway still holds open keeps trusting what it was established with until it reconnects; new connections use the new authority.
