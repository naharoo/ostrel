# 0597. A credential the control port refuses costs its source one of the refusals the token endpoint's limits allow, and nothing else is limited

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 35 asks for a per-source limit on refused credentials only on the control port. [§25.2.1](../spec/25-auth.md) says the limits of the token endpoint are one set for every listener and the control port.

## Decision

A refused bearer token (it does not verify, or maps to no subject), an `Authorization` header that is not a bearer token, and a refused sign-in of the UI (a callback that does not match, or an issuer's refusal) each spend one of the source's allowance of the token endpoint's per-source limits, decided at the node's steady clock. A source over its allowance is answered 429 with `Retry-After` in whole seconds, a problem of type `urn:ostrel:control:rate-limited`, and the refusal is audited `control.denied`. A valid token, a request with no `Authorization` header, a 403 for want of a role, a sign-in that succeeds and a login that only expired spend nothing. The limits are the node's one set, so a source that spent them at the token endpoint finds them spent here.

## Consequences

A flood of refused tokens costs a signature check each, and the answer to the flood is 429 once the allowance is spent, while a valid token still passes. A source behind a shared address that sends many bad tokens is told to wait but is served when its token is valid.
