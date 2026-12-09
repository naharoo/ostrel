# 0190. Span ids are stored on the call and on each attempt: the node draws them and the Backend keeps the first

- Status: Accepted. Amends [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md)
- Date: 2026-12-09

## Context

[§28.1](../spec/28-observability.md) has Ostrel's call and attempt spans emitted at their end by whichever node ends them, with span ids allocated in advance and stored in the call record, so that children can name parents before they are exported. [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md) left open whether the ids are stored (a change of the Backend port, both adapters and the conformance suite) or derived from the `call_id` and the attempt number. The maintainer chose to store them now, in the port and both adapters. Emitting spans, exporting them and `span_id` in logs stay with the milestone that owns the exporter ([DEFERRED.md](../DEFERRED.md)).

## Decision

- **A span id is a `SpanId`**, in `ostrel-backend` with the port's other types: 8 bytes, never all zero, as the W3C trace context has it. Bytes of another length, all zero bytes, and text that is not 16 lowercase hex digits are refused with a typed error, which becomes `BackendError::Invalid` where it reaches a Backend.
- **The node draws the ids; a Backend generates and derives nothing.** `NewCall` carries the span id of the call. `ClaimRequest` carries `attempt_span_ids`: exactly `max` ids, all different, one for each attempt the claim may start. The attempts a claim starts take them in order and the ids left are dropped, so an id is never carried to another claim. A count that is not `max`, or a repeated id, is `Invalid` and writes nothing, and the claim id is not used up (`ClaimRequest::check_span_ids`, which both adapters call).
- **The stored id wins.** An admission that finds its call admitted already (a replay), or joins one (a dedup attach or conflict), leaves the span id stored first. A claim sent again by its claim id returns the invocations, and so the ids, of its first send. A repeat is the same request whatever ids it carries: `NewCall::is_the_same_call_as` and `ClaimRequest::is_the_same_claim_as` compare everything but the ids, and a claim id reused for another claim is still refused.
- **Every attempt has its own id.** The first attempt, a retry, a redelivery and each attempt of a Broadcast branch each take the id of the claim that started them; an earlier attempt's id does not change.
- **Reads return them, and add no method.** `CallRecord.span_id` and `AttemptRecord.span_id` are `Option`, and `Invocation.attempt_span_id` carries the id of its attempt. A record stored before this reads `None`, never an invented id ([0191](0191-storing-span-ids-needs-no-new-layout-version-and-a-record-without-them-reads-none.md)).
- **The draw is injected as the backoff draw is** ([0187](0187-the-backoff-draw-of-a-node-is-injected-into-everything-that-ends-an-attempt.md)): `ostrel_core::span_id_draw::SpanIdDraw` is a source answering a number below a bound, and an id is that number plus one, so none is zero. `AdmissionPipeline` draws one id for each call it admits and `ResponderSessions` one for each invocation a claim may take; the `ostrel` binary passes `SpanIdDraw::RANDOM` to both and a test passes a fixed source.

## Consequences

- A node that emits spans later reads every id it needs from the Backend, whichever node admitted the call or claimed the attempt, and an attempt and the call it belongs to never collide.
- A claim carries `max` ids where it used one or none before: 8 bytes each in the script's arguments. A claim that takes fewer invocations than it may wastes the draws.
- A repeated id is a node bug that is refused loudly. Two draws of 64 bits meet with a probability below 2^-63, so the node does not redraw.
- The adapters know no rule: they store and return what they are given, and the first send stands.
- Two links are shown by no test: that the `ostrel` binary passes its draw to both components, and that the dispatcher a registration's wake builds draws from its sessions. `DEFERRED.md` has the row.

## Alternatives considered

- **Derive both ids from the `call_id` and the attempt number.** Rejected by the maintainer: it departs from the spec's wording, and an id derived from the call id is no longer unrelated to it.
- **A Backend that draws the ids.** Rejected: the adapters would each own a random source, no test could fix an id, and two adapters would draw by two rules.
- **One id per claim, derived for each attempt.** Rejected: it is the derivation again, one level down.
