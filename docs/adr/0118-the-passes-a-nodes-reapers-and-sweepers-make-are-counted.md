# 0118. The passes a node's reapers and sweepers make are counted

- Status: Accepted
- Date: 2026-12-06

## Context

The end-to-end harness orders its negatives ("the retry has not started", "nothing was dispatched") on a condition: that a reaper had its chance after the event. Without a count it could only wait a time. An operator also wants to see a reaper that has stalled, which no existing metric shows: `ostrel_reaper_claims_total` is flat when nothing is due, and so for a healthy node. [§28.3](../spec/28-observability.md) lists metrics, and its rules keep labels to a small fixed set; `kind` is one of its bounded technical labels.

## Decision

Two counters, `ostrel_reaper_passes_total` and `ostrel_sweeper_passes_total`, labelled `kind` and `node`, named as every counter of [§28.3](../spec/28-observability.md) is (a plural noun and `_total`) and bounded by the expiry and sweep kinds.

A reaper pass is counted once the Backend answered its claim, whether or not an entry was due; a sweeper pass once the Backend answered its sweep. A pass whose Backend call failed handled nothing and is not counted, so a reader that waits for `n` more passes of a kind has seen `n` passes that could have handled what was due. The node's Backend wrapper counts them, because a pass of a reaper is one claim and the wrapper is where every Backend call of the node is measured; a pass that handles its entries after the claim is not counted again.

## Consequences

The harness reads `until_reapers_passed(kind)` from these counters and its negatives are read only after a pass that claimed. A stalled reaper shows as a counter that stops rising. A pass that answered but whose handlers failed is counted, since the claim, not the handlers, is what had the chance to see an entry; `ostrel_reaper_claims_total` and the logs say what it did.
