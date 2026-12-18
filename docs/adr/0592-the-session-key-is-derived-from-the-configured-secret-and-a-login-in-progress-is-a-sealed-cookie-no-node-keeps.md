# 0592. The session key is derived from the configured secret, and a login in progress is a sealed cookie no node keeps

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 17 makes the session a stateless cookie sealed with AES-256-GCM, and nothing says how the key is made from `control.session.cookie_key_env|file`, nor where `state`, `nonce` and the PKCE verifier of a login wait for its callback when no node keeps a session record and the callback may reach another node.

## Decision

The secret is at least 32 bytes; HKDF-SHA-256 expands it into one key that seals cookies and one that signs CSRF tokens, so a ciphertext is never a signature. A session cookie holds the subject, the issuer, the mapped attributes, the start and the end, and a random 32-byte CSRF secret; the associated data of a session and of a login in progress differ, so one cannot be opened as the other. A login in progress (state, nonce, verifier, return path, end) is sealed the same way into its own cookie that lasts ten minutes and is ended by the callback, whatever the callback's outcome. A sealed cookie is at most 4096 bytes, and a login whose attributes do not fit is refused with a page saying so and audited `control.denied`. `ostrel dev` makes a random key at start: its cookies end with the process.

## Consequences

Any node holding the key opens any cookie, so a callback may reach another node than the login's start. A secret shorter than 32 bytes is refused. Every node of a cluster must hold the same secret; rotating it ends every session.
