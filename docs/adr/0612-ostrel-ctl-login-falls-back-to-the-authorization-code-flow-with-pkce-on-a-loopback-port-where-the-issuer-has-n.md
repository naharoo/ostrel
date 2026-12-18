# 0612. ostrel ctl login falls back to the authorization code flow with PKCE on a loopback port where the issuer has no device authorization grant

- Status: Accepted
- Date: 2026-12-17

## Context

§25.4 has the CLI use the device authorization grant, or loopback PKCE where the IdP lacks it (RFC 8252, RFC 7636); ADR 0417 built the device grant only.

## Decision

Where the discovery document names a `device_authorization_endpoint` the device grant is used as before. Where it names none and names an `authorization_endpoint`, the login binds `127.0.0.1` on a port of its own, makes a verifier (32 random bytes, unpadded base64url), its S256 challenge and a state of the same kind with `ring`, and builds the authorization request (`response_type=code`, the client id, the redirect `http://127.0.0.1:<port>/callback`, the scopes, the state, the challenge, the `audience` where there is one). It prints the address (so that a launcher that fails loses nothing) and has the system's launcher (`open`, `xdg-open`) open it. The listener answers requests one at a time: any path but `/callback` is answered 404 and ignored (at most twenty), the callback is answered with a page that says to return to the terminal and is read once. A state that is not the one sent ends the login and exchanges nothing; an `error` ends it (`access_denied` is a denial); no code and no error ends it; five minutes without the callback end it. The code is exchanged at the token endpoint as a public client with the verifier. The authorization endpoint must be https or on this machine, as every endpoint of a login (ADR 0417). An issuer with neither grant is refused naming both. `ring` moves from the dev-dependencies of `ostrel` to its dependencies.

## Consequences

A person who logs in on a machine with no browser has the printed address and no way to receive the code (the device grant remains where the issuer offers it); a local process that can reach the loopback port before the person's browser does can end a login but not complete one, since the state is unguessable.

## Amendment (round F1)

The loopback listener reads one request line of at most 8 KiB from a connection and gives each connection 10 seconds, so a local process that connects and sends nothing, or sends a line that never ends, delays the callback by at most that time and costs no memory beyond the limit; it still counts as one of the 20 stray requests the login tolerates.
