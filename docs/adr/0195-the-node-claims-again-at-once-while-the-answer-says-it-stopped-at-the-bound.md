# 0195. The node claims again at once while the answer says it stopped at the bound

- Status: Accepted
- Date: 2026-12-09

## Context

Without a second claim, an invocation behind 257 skipped ones waits for a notification or the poll interval ([ADR 0193](0193-a-claim-passes-over-at-most-256-entries-of-each-queue-and-says-when-it-stopped.md)).

## Decision

`Responders::claim` claims again while the previous answer has `stopped_at_bound` and the registration still has credits, and returns every invocation the claims of that call took. A claim that fails after an earlier one took something is logged and ends the loop: what was taken is returned, because the registration already holds those attempts and dropping them would leave them to end with their leases. The loop ends when a sweep ends, so a queue with permanent junk is read through once per wake and never in a hot loop. The fake Backend of the core models the bound and the cursor as the adapters do, with its own tests.

## Consequences

Behind 0, 255 and 256 passed-over entries one claim is made, behind 257 two and behind 600 three. Each claim of the loop is a claim call of its own, with its own claim id, so a lost answer in the middle repeats as the claim it was.
