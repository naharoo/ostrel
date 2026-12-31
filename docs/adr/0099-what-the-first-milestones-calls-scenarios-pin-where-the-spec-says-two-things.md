# 0099. What the call scenarios pin where the spec says two things

- Status: Accepted. Amended by [0122](0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md)
- Date: 2026-12-05

## Context

The end-to-end scenarios of calls assert what a caller is told, and what `GetCall` says afterwards. Two of them meet a place where the spec says two things, and a node of this release already does one of them.

**A result after the deadline.** [§11.9](../spec/11-call-lifecycle.md) says that when the call deadline passes while an attempt runs, the attempt becomes stopping with the pending outcome `DEADLINE_EXCEEDED`, and the attachments of the call deadline are answered at once. [§13.5](../spec/13-retries-redelivery.md) says that an `OK` of the current attempt "wins if the call/branch has no final result", and [§11.10](../spec/11-call-lifecycle.md) step 5 says that the call completes when its last live attempt ends, "a winning `OK` … makes that result final". A pending outcome is not a final result. [§17.3](../spec/17-cancellation-detach-attach.md) says the same of a cancel: a handler that ignores it and finishes has its late `OK` "recorded as the final outcome". A caller that was answered `DEADLINE_EXCEEDED` therefore holds a different outcome than the record that ends up in `GetCall`.

**A reply over the size limit.** [§9.12](../spec/09-registry.md) lists the size limit among what validating a result means, and says that a result that does not validate ends `RESPONDER_FAILED` with the detail code `INVALID_RESPONSE`. [§27.4](../spec/27-payload-encryption.md) says a larger response ends `RESPONDER_FAILED/PAYLOAD_TOO_LARGE`, and [§16.6](../spec/16-streaming.md) says it of a responder's stream item.

## Decision

**A late result is the outcome of the call.** A result of the only attempt of a call that has a pending outcome and no final one is recorded as the outcome of the call: after a deadline `GetCall` and an attach read `OK` with its payload. The party that was answered `DEADLINE_EXCEEDED` at its deadline keeps that answer; it is the answer to its own wait ([§11.9](../spec/11-call-lifecycle.md)), not the outcome of the call. The scenario `a_result_that_arrives_after_the_deadline_is_recorded_as_the_outcome_and_the_caller_keeps_the_deadline_it_was_told` pins both. The brief of the stage expected the pending `DEADLINE_EXCEEDED` to stay; the spec rows above say otherwise, and a node of this release does what they say.

A cancel follows the same rule today, and [M2.md](https://github.com/naharoo/ostrel/blob/305a5155d/docs/milestones/M2.md) holds the row that settles with this ADR's reading in view whether a caller whose cancel was accepted may later find the handler's `OK`.

**A reply over the limit ends `INVALID_RESPONSE`.** A node of this release ends such a unary attempt `RESPONDER_FAILED/INVALID_RESPONSE` with the detail "payload is N bytes, over the limit of M bytes", executed `UNKNOWN`, and the scenario `a_reply_of_exactly_the_payload_limit_is_delivered_and_one_byte_more_ends_responder_failed` pins it. The sentence of §27.4 is not followed for a unary reply because §9.12, the rule of validating a result, and the table of outcomes in [§12](../spec/12-outcomes.md) name `INVALID_RESPONSE` as the detail of a result that fails validation, and a limit is part of validation there. The streaming chapter's `PAYLOAD_TOO_LARGE` for an item stays for M3.

## Consequences

A scenario of a later work package that settles a cancel against a late `OK` changes the first reading in the same pull request, with its own ADR that amends this one.

The spec still words §27.4 differently; correcting it is the maintainer's, because a requirement without `[SD]` is a product decision. Until then the scenario is the record of what a node does.

## Alternatives considered

- **Refusing the late result and keeping the pending outcome final.** It makes `GetCall` agree with the answer every waiting party got. It also discards a result that a handler actually produced, which a caller that re-attached after its own deadline would otherwise read, and it contradicts the first-wins table of §13.5. Rejected for this release; M2-2 may settle it differently with an ADR.
- **`PAYLOAD_TOO_LARGE` for a unary reply.** It names the cause better, and agrees with §27.4 and with stream items. It changes the detail code of M1 behaviour that a unit test pins and that §9.12 words the other way, and it is a product decision. Left to the maintainer.
