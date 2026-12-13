# 0278. The anonymous-key warning describes the caller a listener without client auth admits

- Status: Accepted. Amends [0268](0268-a-caller-is-anonymous-only-when-neither-a-client-nor-a-user-identified-it.md) (its paragraph on the warning wording)
- Date: 2026-12-13

## Context

[0268](0268-a-caller-is-anonymous-only-when-neither-a-client-nor-a-user-identified-it.md) changed the `QUOTA_KEY_ANONYMOUS` warning for a key that computes to `""` to say that all callers nobody identified "are counted under one counter shared by them". The warning fires for a listener with `require_client_auth: false`. On such a listener a call with no user token is refused (`UserTokenRequired`), so every caller it admits holds a user token: it is not anonymous, its `client.id` is empty, and a quota keyed on `client.id` computes to `""` and is **left out** of its calls. The new wording told an operator that public traffic was throttled under a shared counter when no quota applied to it at all. The anonymous counter of 0268 is correct and stays; it is reached by no caller yet, and the warning must not describe it.

## Decision

1. The warning describes the caller its listener admits: **a caller that no client identified and whose user token gives no attribute the key reads**, the case the evaluation of the key stands for. A key that computes to `""` for it says that the quota is **left out** of that caller's calls; the two other clauses (the key cannot be computed, and the key also reads the call) keep their meaning and say the same of that caller.
2. One warning for each outcome, as before: they are exclusive outcomes of one evaluation, so a quota never has two of them, and each has a case that fires it alone (`each_kind_of_key_that_reads_the_caller_says_what_happens_to_a_caller_nobody_identified` and its twin in `config check`). A second warning for the shared counter is not written: no admitted caller reaches that counter, and a warning about a state no call is in would be the defect again.
3. The classification enum names its first outcome `LeftOut` again, which is what it means.

## Consequences

- The text of the warning changes for every `config check` and push that raised it; [§9.6](../spec/09-registry.md) says what it now says.
- When a path admits a caller nobody identified, a warning about the shared counter is added with it, with its own case.
