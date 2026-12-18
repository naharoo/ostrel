# 0648. The measurements of M7d that said not to change the code

- Status: Accepted
- Date: 2026-12-18

## Context

The performance stage of M7d asked for each of its items to be measured before anything was changed, and for a
change to be made only where the measurement supported it. Five were measured and not changed here, and a sixth, the user token verified once per HTTP call, has its own ADR ([0647](0647-an-http-calls-tokens-are-verified-twice-and-stay-so.md)). This records why, so
that a review does not reopen them without the numbers. Every number is in `docs/benchmarks/m7.md`.

## Decision

- **The poll of a held party served by the notification.** 8 000 held calls on Redis release in 10.3 s at the
  250 ms poll and 4.7 s at a 2 000 ms poll, so a slower poll had 2.2 times to give. A party that a subscribed watch
  serves was made to poll at 8 times the interval, test first, and removed: the release took 10.8 s and 8.6 s,
  because with 8 000 calls held Redis has 652 pub/sub channels, the rest of the watches having hit their open
  bound (single runs, n=1, and the bound is inferred from the channel count). The notification serves too few
  parties to carry the poll. What would help is a subscription that does not
  serialise, or a smaller read than the call's whole record, which is a Backend method with conformance on both
  adapters.
- **The Redis revision sweep's index.** An idle run takes 7.3, 30.7 and 137.9 ms at 1 000, 5 000 and 20 000
  contracts, once a sweep interval. An index of the contracts with more revisions than the count needs the
  retention at push time, and a lowered `registry.retained_revisions` would leave the contracts between the two
  counts unswept until their next push, which changes what a config change does today. No registry has thousands of
  contract packages.
- **The claim behind passed-over entries and the wake hand-off.** 1 script behind 100 entries, 4 behind 1 000, 40
  behind 10 000 (89 ms); 2 scripts per enqueue with nothing passed over. The numbers first recorded for a wake
  behind a backlog came from a rig that did not follow a continuation and are withdrawn. The corrected rig found
  a product defect instead: with ten or more registrations the claims behind a backlog they cannot take do not
  stop (about 5 000 to 8 000 claim scripts in 10 s, Redis's script thread busy), recorded in
  [ADR 0652](0652-a-group-whose-registrations-cannot-take-a-backlog-claims-it-again-without-end.md). Not fixed in M7:
  the claim has no cursor by design (ADR 0196) and a fix is a different queue structure.
- **The Session's slots and caps.** `STREAM_STEPS_IN_FLIGHT` at 2, 8 and 16 and `STREAM_FRAMES_PARKED` at 8 and 128
  give the rates of the shipped 4 and 32 within the spread on Redis. No rig here has a slow Backend, which is the
  case the values matter for.
- **`mimalloc` on Redis.** musl with `mimalloc` against musl's allocator on Redis, aarch64: 1 355 and 1 281 calls a
  second with overlapping ranges, so no difference shown. The node waits on Redis, not on its allocator; it stays
  because it is the status quo and M6's 4.8 times on the memory Backend put it there. x86_64 was not measured (no
  machine, no emulator in the build container).

## Consequences

- Each has a row of `DEFERRED.md` with the numbers and who takes it.
- The harness gained what the measurements needed: the `http`, `revision-sweep` and (behind a backlog) `herd`
  benchmarks, and two lines of the `connections` benchmark's output (the time of the last result and the channel
  count), which are single runs (n=1).
