# 0118. The passes a node's reapers and sweepers make are counted

- Status: Accepted
- Date: 2026-12-06

## Context

The end-to-end harness orders its negatives ("the retry has not started", "nothing was dispatched") on a condition: that a reaper had its chance after the event. Without a count it could only wait a time. An operator also wants to see a reaper that has stalled, which no existing metric shows: `ostrel_reaper_claims_total` is flat when nothing is due, and so for a healthy node. [§28.3](../spec/28-observability.md) lists metrics, and its rules keep labels to a small fixed set; `kind` is one of its bounded technical labels.

## Decision

Two counters, `ostrel_reaper_passes_total` and `ostrel_sweeper_passes_total`, labelled `kind` and `node`, named as every counter of [§28.3](../spec/28-observability.md) is (a plural noun and `_total`) and bounded by the expiry and sweep kinds.

A reaper pass is counted when it is **over**: its claim was answered and every entry it claimed was handled, or failed and was left for its claim ttl, whether or not an entry was due. A pass that deferred an entry because its handling window had run out is not counted: it did nothing for that entry, and a check that nothing happened after a counted pass must not read it. A sweeper pass is counted once the Backend answered its sweep, which is the whole of it. A pass whose Backend call failed handled nothing and is not counted. The reaper counts its own pass at its end, because only it knows its entries were handled; the node's Backend wrapper counts the sweeps and the entries a claim returned, since a sweep is one call. A reader that waits for two more passes of a kind than it read at a call has seen a pass that claimed after the call (the first of the two may have claimed before it, the second only began once the first was over) and handled everything it claimed, so a negative read after them is read after the claim and the handling both.

## Consequences

The harness reads `until_reapers_passed(kind)` from these counters and its negatives are read only after passes that claimed and handled. A stalled reaper shows as a counter that stops rising, including one whose handler never returns. A pass whose handlers failed is counted, since every entry had its chance and the entries come due again; `ostrel_reaper_claims_total` and the logs say what it did.
