# 0281. A conformance code claims only what it observes, and a branch's token is not handed out once the branch ended

- Status: Accepted. Amends [0273](0273-the-memory-adapter-keeps-a-forwarded-token-in-one-place-and-no-port-operation-returns-it-once-the-call-is-terminal.md)
- Date: 2026-12-13

## Context

Two defects of [0273](0273-the-memory-adapter-keeps-a-forwarded-token-in-one-place-and-no-port-operation-returns-it-once-the-call-is-terminal.md) and its codes, found by the last review of M4a.

**F357 claimed more than it checked.** The catalogue and 0273 presented F357 as cross-adapter proof that an admission that attached to a Dedup Record, or conflicted with it, keeps no token. Every check it made passed with the memory fix reverted: such an admission stores no call (`call` is `None` either way), its answer holds no token by type, and its replay has the same shape; on Redis `admit.lua` writes no token to the answer key at all. The copy the fix removed is not reachable through the port. F357 had been red at first only because it also asserted F355's defect on the holder's claim.

**The adapters disagreed about a finished branch.** Memory clears a Broadcast branch's token when the branch completes, so a claim of that branch sent again hands out none. Redis keeps one token on the call hash until the whole call ends, and its claim script read that field, so the same claim handed out the token while another branch ran. No code checked the state between "both branches run" and "the call ended".

## Decision

1. **F357 is withdrawn to what it observes.** It is renamed (`…stores_no_call_and_is_answered_the_same_when_sent_again`) and pins that an admission that attached or conflicted stores no call, before and after the call that holds the record ends, and is answered as a replay when sent again. It no longer repeats the holder's token checks (F347 to F356 own them). The retention of a token in the answer kept for such an admission is pinned by the memory adapter's own test, `an_answer_keeps_no_forwarded_token_of_a_call_that_was_never_stored`, and nothing else: no conformance code is claimed for it. Mutation checks: a memory adapter that stores a call for an attach fails F357; one that keeps the token in the dedup answer fails the unit test and not F357, which is what this decision says.
2. **A claim sent again for a branch that ended hands out no token, in both adapters**, while the call's own record keeps it until the whole call ends (F353). The branch has no use for it once it ended, and not handing it out is the safer of the two behaviours, so it is memory's behaviour that stands and Redis changes: the claim script hands out the token only when the branch it names has not completed. The spec sentence "the token the call holds then" now says it ([§19](../spec/19-backend-abstraction.md), [§20](../spec/20-backend-memory.md)).
3. **F358** covers the state between: a Broadcast under `All` and `FirstOk`, one branch ended and one running; the claim of the ended branch sent again hands out none, and that of the running branch hands out the token. Mutation checks: Redis without the branch test fails F358 on Redis, Valkey and Redis over TLS; the memory adapter without the branch's clearing fails F358.

## Consequences

- No conformance code in this catalogue claims a copy it cannot observe; the adapter's own tests carry such claims and are named as the guard.
- A new adapter that keeps one token per call, as Redis does, has to withhold it from a claim of an ended branch.
