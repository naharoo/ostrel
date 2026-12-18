# 0594. The sign-in page names five causes and echoes none, and a person with no role is told so on a page of its own

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 45 asks the sign-in page to tell why the last attempt failed (the issuer refused, the response did not match, the session ended) and a person whose attributes give no role to be told so on a page of its own, audited `control.denied`.

## Decision

A failed login or an ended session sends the browser to `/ui/signin?error=<cause>`, with the cause one of `issuer_refused`, `mismatch`, `session_ended`, `login_expired` and `issuer_unavailable`; the page prints a fixed sentence for each and ignores any other value, which is never written into the page. A callback with a state that is not the login's, no state, no code, a changed or absent nonce, an ID token that does not verify or is for another audience is `mismatch`; an error of the issuer or a refused code exchange is `issuer_refused`; a callback with no login in progress or one older than ten minutes is `login_expired`. A person whose attributes give no role is answered 403 with the page "holds no role", no session is made, and the refusal is audited `control.denied`; a person whose attributes do not fit a cookie is answered 400 with a page saying so. A role is evaluated again on every request from the stored attributes, so a session whose attributes no longer give a role is answered with the no-role page and audited.

## Consequences

The page leaks nothing of the issuer's error text. A change of `auth.control.roles` reaches live sessions at their next request.
