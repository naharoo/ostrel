# 0101. Quotas are checked by `admit`, and a slot is a call that is not terminal

- Status: Accepted
- Date: 2026-12-05

## Context

[§26.2](../spec/26-quotas-capacity.md) says what an EXACT-mode quota is and [§19.3](../spec/19-backend-abstraction.md) that `admit` enforces it atomically. The port carried `QuotaCheck` and `Admission::Throttled` since the first milestone, but both adapters refused a call that named a quota. Making them enforce it leaves what the spec leaves to the implementation: the order of the checks against the Dedup lookup, what a concurrency slot is and how it ends, what a refusal by a full key tells the caller to wait, how the GCRA is rounded, which terms are refused, and what a replayed `admit` consumes.

## Decision

**One decision rule, in `ostrel-backend`.** `RateTerms` turns a rate and a burst into whole microseconds and decides a call against a theoretical arrival time (`RateTerms::decide`). The memory adapter calls it; the Redis script applies the same formula in Lua to the interval and tolerance the node sends it, so the Backend's clock is the only time either reads. The conformance code F146 holds the two together at the boundary of the burst, one microsecond either side of an interval, and after an idle.

**Rounding.** The emission interval is `1/rate` rounded **up** to a whole microsecond, so a key is never admitted faster than its rate. A rate above one call per microsecond is refused (a finer interval is not representable), as is a burst whose span is longer than a year, which keeps every arrival time within the integers a script holds exactly. A state whose arrival time is not after now is as good as none, so the `Quotas` sweep deletes it.

**Order of the checks inside `admit`.** Replay of an admitted call, stored answer of an attach or conflict, then the rate quotas (nothing consumed), the Dedup lookup, and, for a new call only, the concurrency quotas (nothing consumed), and then, only if all passed, the writes. An attach and a conflict therefore consume rate and no slot (F23), a throttled admit consumes nothing of any quota and writes no call, no Dedup Record and no deadline entry (F21), and a call id sent again after its answer was lost consumes nothing a second time because it is found before any quota is read (F148). This is the order [§26.2](../spec/26-quotas-capacity.md) gives, made precise by what a refusal leaves behind: the spec says the quotas come before the Dedup claim, and an attach must not take a slot. A refusal by a later quota leaves the earlier ones unconsumed because consumption is the last step.

**A slot is a call that is not terminal.** A concurrency key holds the call ids that took a slot. A slot counts while its call record exists, has not expired and is not completed. Nothing releases a slot when a call ends: the call stops counting, so every transition that ends a call, those added later included, frees its slot, and a terminal transition whose answer was lost, or a node that dies between it and anything it would have done afterwards, cannot release it twice or never. `admit` prunes the stale holders of the keys it checks, and `sweep(Quotas)` prunes the rest and deletes spent rate keys. A call whose attempt is stopping is not terminal and keeps its slot, and no time releases one, however far past its deadline the call runs (F19, F20). The cost is one lookup of a call record per holder of a key checked at admission, which is at most the limit of the key plus the holders not yet pruned.

**`retry_after` of a full key.** A slot frees when a call ends, which the Backend cannot predict, so a refusal by a concurrency quota reports a `retry_after` of zero: no time to wait is known. The caller's retry rule, not the Backend, decides how long to wait before asking again.

**What a refusal reports.** `Admission::Throttled { quota, retry_after }` names the quota that refused: the first rate quota in the order of the call's quotas, else the first concurrency quota. It has no `made`: it made and moved nothing, a node counts it once per `admit` that returned it, and it is evaluated afresh when sent again.

**Terms the Backend refuses.** A rate that is not above zero or not finite, a rate that is too fine, a burst or a limit of zero, a burst that spans more than a year, and a quota named twice for one key in one call are `Invalid` and consume nothing (F147). The Backend does not choose which quotas apply to a call, evaluate a key's CEL expression or decide a retry.

**The stored shape** gains keys only: `quota:rate:{key_hash}`, `quota:rate:expiry`, `quota:slots:{key_hash}` and `quota:slots:index`, where `key_hash` is the lowercase hex of `sha256(quota_name || 0x00 || key)`; the quota's name is part of the hash and so of the key. A node of the previous version never admits a call that names a quota, so it never reads them. The layout version stays `1`, no migration is written and `ostrel migrate` is unchanged. The spec's earlier shape, `quota:rate:{name}:{key_hash}` and a `quota:conc` sorted set, was never written by any version.

## Consequences

- `admit` enforces EXACT rate and concurrency quotas on both adapters, and `sweep(Quotas)` is a real sweep on both. The core still refuses an op that sets quotas (`supported_semantics`) and does not sweep `Quotas` until M2-2 lifts them; the local mode and the choice of which quotas apply to a call are M2-2's.
- The rule is written twice, in Rust and in Lua, and a change to either is a change to F146 first.
- A key checked at admission reads one call record per holder, so a limit in the thousands costs that many reads per admit on Redis. A counter kept beside the set would make it constant, at the price of a second thing a lost answer could leave wrong; it is a candidate if the benchmark of M2-4 shows the reads.

## Alternatives considered

- **Release the slot in every transition that ends a call.** Rejected: the memory Backend completes a call in five places and the Redis scripts in three, so a new transition could forget it, and a lost answer could release a slot twice. Counting by state needs no hook.
- **A `retry_after` of a fixed interval for a full key.** Rejected: it would make the Backend decide a retry.
- **A rate counted in floating-point seconds.** Rejected: the two adapters would disagree at a boundary; whole microseconds agree exactly.
- **Consume the rate quotas as they are checked.** Rejected: a refusal by a later quota would leave the earlier ones consumed, which F21 forbids.
