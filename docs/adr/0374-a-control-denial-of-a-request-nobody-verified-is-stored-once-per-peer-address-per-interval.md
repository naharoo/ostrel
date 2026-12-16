# 0374. A control denial of a request nobody verified is stored once per peer address per interval

- Status: Accepted. Amends [0360](0360-an-authorization-header-that-carries-no-bearer-token-is-audited-as-a-control-denial.md)
- Date: 2026-12-14
- Relation: Amends [0360](0360-an-authorization-header-that-carries-no-bearer-token-is-audited-as-a-control-denial.md)

## Context

0360 audits every refused request before a token is read, so anyone who can reach the control port could append to the Backend at request rate, for `audit.retention` (168 h by default), on a Backend that may run `noeviction`, until every Backend write of the cluster failed.

## Decision

A `control.denied` for a request with **no verified principal** (no token, a malformed header, a token that does not verify) is always logged, and stored in the Backend at most once per peer address per `UNVERIFIED_PEER_INTERVAL` (10 s), on the Backend time the audit log already reads (no second clock). The log remembers at most 4,096 addresses; an address beyond that is not stored until an entry ages out. A denial of a **verified** principal (a role check) and every other record is stored every time. The §28.4 clause is marked `[SD]`.

Whether the control port needs a rate limit of its own is a question for the maintainer, recorded in `docs/DEFERRED.md`.

## Consequences

A flood of unauthenticated requests writes at most one record per peer per interval, and its lines remain in the log. Behind a proxy every request has the proxy's address, so one record per interval is all the Backend keeps of them.
