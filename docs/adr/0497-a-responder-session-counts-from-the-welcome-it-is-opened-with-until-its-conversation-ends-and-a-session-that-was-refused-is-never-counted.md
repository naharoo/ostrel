# 0497. A Responder Session counts from the Welcome it is opened with until its conversation ends, and a Session that was refused is never counted

- Status: Accepted
- Date: 2026-12-15

## Context

[§28.3](../spec/28-observability.md) names `ostrel_sessions`, a gauge with the label `node` only. A Session ends by the responder hanging up, a stream that breaks, a protocol violation, a token that is spent or does not renew, the node's drain, or a Backend write that refuses a resume.

## Decision

The node's `ResponderUseCases` carry the gauge as an `OpenCount`; the Session takes a guard when it is opened, after the `Hello` is read, authenticated and, for a resume, re-bound, and holds it in the conversation that serves it. Whatever ends the conversation drops the guard, before the stream of the Session closes, so a reader of the end of the stream sees the gauge already down. A `Hello` that is refused, an RPC whose first frame is no `Hello`, a frame sent before the `Welcome` and a resume the node could not write never reach the conversation and are never counted.

## Consequences

The gauge is the number of conversations of this node, which is the number of Sessions a responder can be served on. A Session that the node's runtime drops with its tasks is counted out by the same drop.
