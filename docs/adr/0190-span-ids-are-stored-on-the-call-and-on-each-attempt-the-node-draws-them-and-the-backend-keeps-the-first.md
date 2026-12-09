# 0190. Span ids are stored on the call and on each attempt: the node draws them and the Backend keeps the first

- Status: Accepted. Amends [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md)
- Date: 2026-12-09

## Context

[§28.1](../spec/28-observability.md) has Ostrel's call and attempt spans emitted at their end by whichever node ends them, with span ids allocated in advance and stored in the call record, so that children can name parents before they are exported. [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md) left open whether the ids are stored (a change of the Backend port, both adapters and the conformance suite) or derived from the `call_id` and the attempt number. The maintainer chose to store them now, in the port and both adapters. Emitting spans, exporting them and `span_id` in logs stay with the milestone that owns the exporter ([DEFERRED.md](../DEFERRED.md)).

## Decision

- **A span id is a `SpanId`**, in `ostrel-backend` with the port's other types: 8 bytes, never all zero, as the W3C trace context has it. Bytes of another length, all zero bytes, and text that is not 16 lowercase hex digits are refused with a typed error, which becomes `BackendError::Invalid` where it reaches a Backend.
- **The node draws the ids; a Backend generates and derives nothing.** `NewCall` carries the span id of the call. The span id of an attempt is drawn when the attempt is created, by the node that creates it, and travels with the invocation: `Target::Group` and `Target::Unassigned` of a dispatch carry it, `Target::Broadcast` carries one for each group (`BranchTarget`), and `Next::Redeliver` carries the one of the attempt the redelivery creates. Every path that creates an invocation has one of these arguments: a Backend never creates an invocation on its own (no reaper script enqueues), so no id is ever missing. The id is a required field, never an `Option`.
- **A claim carries no ids.** It copies the id stored with the invocation into the attempt's record and into `Invocation.attempt_span_id`. The claim's request is the same request whatever it carries.
- **The stored id wins.** An admission that finds its call admitted already (a replay), or joins one (a dedup attach or conflict), leaves the span id stored first. A dispatch or a redelivery sent again finds its precondition gone and is `Stale`, so the id of its first send stands (no path through the port enqueues the same attempt of a branch twice: a dispatch applies only to a call not yet dispatched or backing off to this attempt, a redelivery only to the end of the current attempt, so the adapters write the id plainly); a claim sent again by its claim id returns the invocations, and so the ids, of its first send. `NewCall::is_the_same_call_as` compares everything but the span id, and a claim id reused for another claim is still refused.
- **Every attempt has its own id, read from the call whether it was claimed or not.** `BranchRecord.dispatched` lists the id of every attempt a dispatch or a redelivery created, in the order of the attempts, so an attempt that ends in the queue (the queue expiry, a cancel or the deadline while queued) is read with its id, which is what [§28.1](../spec/28-observability.md) needs to emit its span.
- **Reads return them, and add no method.** `CallRecord.span_id`, `AttemptRecord.span_id` and `Invocation.attempt_span_id` are `SpanId`, the id of the call's admission and of the attempt's dispatch; a claim copies the id stored with the invocation and invents none.
- **The draw is injected as the backoff draw is** ([0187](0187-the-backoff-draw-of-a-node-is-injected-into-everything-that-ends-an-attempt.md)): `ostrel_core::span_id_draw::SpanIdDraw` is a source answering a number below a bound, and an id is that number plus one, so none is zero. `AdmissionPipeline` draws one id for each call it admits and gives its draw to the `Dispatcher` it builds, which draws one for each attempt a dispatch creates (one for each branch of a Broadcast); the reapers redeliver with the dispatcher's draw. `ResponderSessions` holds the draw of the ids of progress reports, which a Session of the edge calls once for each report it receives from a responder ([0192](0192-the-backend-stamps-a-progress-report-with-its-own-time.md)). The `ostrel` binary passes `SpanIdDraw::RANDOM`, and a test passes a fixed source.

## Consequences

- A node that emits spans later reads every id it needs from the Backend, whichever node admitted the call or dispatched the attempt, and an attempt and the call it belongs to never collide. An attempt nobody claimed has its id too.
- The claim stays as simple as it was before span ids: it has no id arguments to check and none to drop.
- A dispatch that is `Stale` has drawn an id for nothing, which costs a number.
- A repeated id is a node bug. Two draws of 64 bits meet with a probability below 2^-63, so the node does not redraw and the Backend does not check.
- The adapters know no rule: they store and return what they are given, and the first send stands.
- Two links are shown by no test: that the `ostrel` binary passes its draw to the pipeline, and that the dispatcher a registration's wake builds draws from the same source. `DEFERRED.md` has the row.

## Alternatives considered

- **Derive both ids from the `call_id` and the attempt number.** Rejected by the maintainer: it departs from the spec's wording, and an id derived from the call id is no longer unrelated to it.
- **A Backend that draws the ids.** Rejected: the adapters would each own a random source, no test could fix an id, and two adapters would draw by two rules.
- **The claim carries the ids of the attempts it may create** (the first design of this record). Rejected: an attempt that ends in the queue is never claimed and so never has an id, against the spec's "pre-allocated at admission/dispatch", and a claim that takes fewer invocations than it may wastes draws and has two more failure modes (a count and a repeat).
