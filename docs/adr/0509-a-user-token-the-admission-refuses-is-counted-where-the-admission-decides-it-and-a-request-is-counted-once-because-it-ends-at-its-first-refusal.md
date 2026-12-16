# 0509. A user token the admission refuses is counted where the admission decides it, and a request is counted once because it ends at its first refusal

- Status: Accepted. Amends [0498](0498-a-refused-credential-is-counted-once-where-it-is-decided-under-a-surface-and-a-reason-from-closed-sets.md)
- Date: 2026-12-15

## Context

[0498](0498-a-refused-credential-is-counted-once-where-it-is-decided-under-a-surface-and-a-reason-from-closed-sets.md) counts a refused credential where it is decided. A gRPC Invoke carries its user token in the call header, and only the admission verifies it, so a refused user token (expired, invalid, of an unknown issuer, on a Listener that takes none) was refused and never counted on a gRPC Listener, while Cancel, GetCall, Attach, Sessions and the HTTP edge counted theirs.

## Decision

The admission pipeline counts a refusal of the caller's credentials that its own identification makes, by the surface of the request's Listener (`grpc` or `http`), under the reason of the refusal. It counts through the node's metrics when the pipeline is measured.

A request is counted once: every count is made at a refusal that ends the request, and a request ends at its first refusal. The HTTP edge reads the user token before the body and ends the request when it refuses it, so the admission never sees that request; a request the edge passed reaches the admission, which counts only a refusal of its own (a token that expired between the two reads). A client token is read in the same way: the edge authenticates and counts, the admission identifies again and counts only a refusal the edge did not make.

## Consequences

`unknown_issuer` and `not_accepted` are reachable on gRPC through Invoke, the RPC that carries most traffic. The count lives in the pipeline and not in the edges, so an edge that adds a way to reach the admission counts its user tokens without writing a count.
