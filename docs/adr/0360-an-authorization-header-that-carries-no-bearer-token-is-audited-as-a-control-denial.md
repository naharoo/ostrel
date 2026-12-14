# 0360. An `Authorization` header that carries no bearer token is audited as a control denial

- Status: Accepted; Amended by [0374](0374-a-control-denial-of-a-request-nobody-verified-is-stored-once-per-peer-address-per-interval.md)
- Date: 2026-12-14

## Context

Only a token that verified and was rejected was audited, so a client that sent nothing usable, or probed with a Basic credential, left no record.

## Decision

Every request the control port refuses before a token is read is audited as `control.denied` with outcome `denied`, an empty subject, the peer address and, as `detail`, the reason the answer gives: no header, a header that is not text, one without a token, one that is not a bearer scheme, an empty token.

## Consequences

A probe of the control port is visible in the audit log. The log gains one record per refused request, which an attacker can multiply; the retention bounds it and a rate limit on the control port is the answer if it matters.
