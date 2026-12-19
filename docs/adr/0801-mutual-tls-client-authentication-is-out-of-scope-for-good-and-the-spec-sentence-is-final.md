# 0801. Mutual TLS client authentication is out of scope for good, and the spec sentence is final

- Status: Accepted
- Date: 2026-12-19

## Context

A TLS listener authenticates callers by token only. The spec says "mTLS client authentication is out of scope" ([§25.2.2](../spec/25-auth.md)), and a row of `DEFERRED.md` kept the question open until the maintainer changed that sentence.

## Decision

- The sentence stands as written and is final: a node never asks a client for a certificate and never identifies a caller by one. The row is deleted.
- A deployment that must identify a caller by certificate terminates mutual TLS in front of the node (a proxy or mesh) and passes the caller on with a token the node verifies; nothing in the node changes for it.
- A request to build client certificates is a new decision with its own ADR, not a reopening of a row.

## Consequences

Callers are identified by tokens, as the spec promises; no guarantee depends on a certificate. A deployment that wants certificates carries the operational cost of a terminating hop.

## Alternatives considered

- Verifying client certificates in the listener: a second identification path, with its own revocation and mapping rules, that every authorization rule would have to name; the token path already identifies every caller.
