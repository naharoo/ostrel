# 0481. The exporter trusts the sampled flag of the span it is handed, and three limits of the span records

- Status: Accepted. Amends [0467](0467-a-move-says-whether-the-trace-of-its-call-is-sampled.md)
- Date: 2026-12-15

## Context

"Is this trace sampled" is read in two places: the adapters and the node's gate on a move read the stored
`traceparent` text through `ostrel_backend::types::is_sampled`, and the exporter's sink reads the sampled bit of the
flags of the span it is handed. The span's flags are the ones admission parsed or minted for the same stored
`traceparent`.

## Decision

- **One home for the decision, the exporter trusts its input.** The decision is `is_sampled` on the stored trace
  context, read once per call (admission for the stored attributes, the Backend for every move). The sink does not
  decide: it exports the spans whose own flags have the bit and drops the others as a last guard. The two readings
  differ only on trace text admission never stores, because admission writes a parsed or a minted `traceparent`.
- **A4, stated:** the `queued_at` of an attempt of a call written before the field existed is the admission time of
  the call, which is a made-up start, not an absent one (`DispatchedAttempt.queued_at` is not optional). Nothing
  is deployed, so only a development cluster running across an upgrade can show it.
- **A6, stated:** a redelivery writes the ended attempt twice in one script. Whether the attempt redelivers is known
  only after the deadline handling that may clear a pending outcome, so the flag cannot be set before the first
  save. The cost is one more encode and `HSET` on the lost-lease and redelivering-result path; the atomicity is
  unchanged.

## Consequences

- A sink given a span with the bit set exports it whatever the call's record says; the callers hold the guarantee.
