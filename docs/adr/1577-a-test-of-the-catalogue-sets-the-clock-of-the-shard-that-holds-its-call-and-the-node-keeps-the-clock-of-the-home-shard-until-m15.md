# 1577. A test of the catalogue sets the clock of the shard that holds its call, and the node keeps the clock of the home shard until M15

- Status: Accepted
- Date: 2026-12-31

## Context

[ADR 1515](1515-the-catalogue-runs-on-shards-whose-clocks-are-apart-with-the-keyed-calls-listed-as-deferred.md) runs the catalogue on four shards whose clocks are 600 s apart and lists eleven tests as deferred (f22, f24, f48, f101, f139, f144, f145, f156, f182, f301, f309). Each keeps a call under an idempotency key, which a Backend of several shards places on the shard of the key, not on the shard of the other sample calls. That shard reads the clock the tests move shifted by its own offset, and the eleven tests mixed two clocks: they expected the time they had made the call for where the shard stamped its own (`admitted_at` of the call and of its Dedup Record, `requested_at` of a cancel, the expiry of a record), and they set the clock the tests move to a time the shard had stamped (a deadline, the end of a window, a retry time), so that the shard read that time shifted by its offset. Run unlisted, all eleven failed, each on its first expectation of a time: the call and the record said the admission time plus 1 200 s where the test said the start; f24 and f139 compared an expiry of the shard with one of the test clock; f156, f301 and f309 set the clock to a time of the shard and the shard read it 1 200 s later.

ADR 1515 gives the time rule: a time is stamped on the shard that stores it, or derived from a time that same shard returned, and the Backend decides every transition on its own shard.

## Decision

**The fixtures keep a clock per call.** What a sample call is admitted at is the time its admission answered (ADR 1515). The same table now also remembers the time the test made the call for, and so the offset of the shard that holds the call from the clock the tests move (the time answered minus the time made for). Two functions of a sample call turn a time into the other clock:

- `shard_time_at(test_time)`: the time the call's shard reads when the clock the tests move reads `test_time`; for a time the test read from the clock and compares with a time the shard stamped (the end of a completion, the moment of a cancel);
- `test_time_at(shard_time)`: the time to which the clock the tests move is set so that the call's shard reads `shard_time`; for every time a test derives from the call's own times (its deadline, the end of its record's window, a retry time) and wants the shard to read.

Both are the identity for a call whose shard reads the clock the tests move, so a factory whose shards read one clock behaves as before, and no other test changes. The eleven tests, and the helpers they share (`timed_out_for_retry`, the moves a call reports), take every expected time from `admitted_at()` of the call and every clock they set from `test_time_at`. What the tests assert about behaviour is unchanged. A time sent to the Backend is, as before, derived from a time the shard of the call returned; a time read from the clock the tests move is never compared with one the shard stamped without going through the two functions.

**The deferred list leaves.** The `deferred` method of the factory, the check that its entries name tests of the catalogue, and the entries are removed: nothing else uses them, and a catalogue test that cannot run on a vehicle must not be able to count as run.

**The node keeps the clock of the home shard.** The node does not read the offset of the shard of a call in this change. Its timers (queue expiry, retry timers, waiters) compare the times of a call with `backend_now`, the node's estimate of the home shard's time. With shards minutes apart a timer may wake early or late, and the Backend decides every transition on its own shard and answers stale, so no call is mis-ended and no delivery or safety guarantee depends on the node's reading. A per-shard offset would be read from the answers of the shard (the time its admission or a transition answered, against the node's clock) and used wherever a timer compares a call's time with `backend_now`, in about ten modules of `ostrel-core`; that is a change of behaviour of the node that needs its own tests and its own measurement of how far timers drift, and it belongs with the native Backend (M15), whose shards are built to be read this way. Until then the run proves what it proves (ADR 1515): no shard is sent a time its own clock did not return; the divergence of a call's shard from the home shard is skew-tested by the catalogue entries that skew one clock.

The guardrail held: none of the eleven needed a shard to decide a transition off-shard, or the Backend to change; each was the fixture reading a clock that was not the shard's.

## Consequences

The full catalogue, with no entry deferred, is green on four shards whose clocks are 600 s apart. A new keyed-call test sets clocks through `test_time_at` and expects times through `admitted_at()`, or it fails on the shards-apart run. The per-shard clock offset in the node remains deferred, now alone under its issue.

ADR 1515's list is superseded by this decision: its consequences line, "the factory that closes the eleven removes the list", is done.
