# 0273. The memory adapter keeps a forwarded token in one place, and no port operation returns it once the call is terminal

- Status: Accepted. Amends [0267](0267-a-forwarded-token-is-a-field-of-the-call-record-of-its-own-and-the-backend-deletes-it-when-the-call-becomes-terminal.md). Amended by [0281](0281-a-conformance-code-claims-only-what-it-observes-and-a-branchs-token-is-held-until-the-call-ends.md): what F357 pins, and the token of a branch that ended, [0291](0291-the-consequences-of-adrs-0267-0268-0271-0273-and-0280-are-corrected-here-and-not-in-place.md)
- Date: 2026-12-13

## Context

[0267](0267-a-forwarded-token-is-a-field-of-the-call-record-of-its-own-and-the-backend-deletes-it-when-the-call-becomes-terminal.md) says the Backend deletes a call's forwarded token in the step that makes the call terminal, "so no ending the core can forget". The memory adapter did not keep that promise, in two places the ADR did not name:

- It copied the token into the admitted call beside the record, into the cache that replays a claim sent again within `CLAIM_REPLAY_WINDOW`, and into the answer it keeps for an admission that attached to a held Dedup Record or conflicted with it. Completing a call cleared the first two copies it knew of and never touched the replay cache, so a node that sent the same claim after the call ended was handed the invocation with the raw token, and on a node that claimed nothing more the token stayed in the process with no time limit. The answer kept for an `Attached` or `Conflict` admission belongs to a call that never existed, so no ending could clear it.
- Redis kept no such copy, so the two adapters disagreed, which the conformance suite exists to prevent. The suite did not see it because every code read the token through `Backend::call` alone, while an invocation is built from another field of the stored call, and F354's claim after the end used a new claim id and never reached the replay cache.

## Decision

1. **The memory adapter holds a call's token in one place: the call record of the stored call** (of a Broadcast, the record of each branch and the call-level record its head carries until the dispatch). The admitted call it keeps for replays of `admit` never holds it, an invocation is built from the record, and completing the call deletes it.
2. **A cache never holds a token.** The claim-replay cache keeps the invocations a claim answered without their tokens, and a claim sent again is given the token the call holds at that moment: the same token while the call runs, none once it has ended. The answer kept for an admission that attached or conflicted keeps its call without the token: the same call sent again is still the same call, because a token is no part of what makes two sends the same.
3. **The property is reachability, not a field.** Once a call is terminal, no operation of the Backend port returns its token. The operations whose results can hold a token are the ones whose result types contain a `ForwardedToken`: `claim_invocations` (through `Invocation`) and `call` (through `CallRecord`); `admit` takes the token and answers an `Admission`, which holds none. The conformance codes F355 and F356 read both after each ending and send the first claim of every attempt again with its own claim id, which must hand out the same attempts so that the replay is proved to have happened; while the call runs, the replay carries the call's token. F357 pins that an admission that attached or conflicted stores no call and so no token.
4. **A new field is covered by the same rule**: a copy of the token in a new place of an adapter is a defect the codes find when an operation returns it, and a place the port cannot reach is a place the adapter's own tests pin (the claim-replay cache and the dedup answers have such tests in the memory adapter).

## Consequences

- [0267](0267-a-forwarded-token-is-a-field-of-the-call-record-of-its-own-and-the-backend-deletes-it-when-the-call-becomes-terminal.md) is true of both adapters. Its statements that the deletion is atomic with the ending and that no ending the core can forget hold for the memory adapter because the one copy goes with the ending, and the cache and the answer hold none.
- What an `Attached` or `Conflict` answer retains is not observable through the port; F357 pins the observable half (no call, no record, a replay answers as a replay) and the memory adapter's own test pins the retention. Redis stores no token in its `admit:{call_id}` hash.
- Redis replays a claim by reading the call's hash, which holds the one copy, so a replay there is the same property by construction; the replay codes cannot be broken on Redis without breaking the record check that comes first.
- A branch of a Broadcast that has ended while the call runs may hand out no token to a claim sent again in memory and the token in Redis, which holds one copy for the call; the codes do not pin that case, because the rule is about a terminal call.
