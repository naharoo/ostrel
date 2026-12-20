# Product bugs in shipped Rust, found by the TypeScript SDK work (to lift into the PR as their own item)

Both were found while porting the responder half (`sdks/ts/packages/sdk/src/responder/session.ts`) from
`crates/ostrel-sdk/src/responder/session.rs`, and by a conformance scenario of the TS driver. Neither was fixed by the TS
work (no `crates/**` change in wp/m9e). The user routed them to a merge agent (`.brief/handoff.md`).

## 1. Welcome wait had no bound (session.rs:409 in the tree the finding was made on)
- Symptom: `carry` awaited the node's Welcome frame on a Session stream with no bound. A node, or a proxy in front of it,
  that accepts the stream and sends nothing left the responder waiting forever; no later wait (heartbeat, lease) is armed
  until the Welcome arrives.
- How found: writing the TS port's `no_welcome` wait (`session.ts`, the `no_welcome` broken kind) and finding no Rust bound
  to name or to copy; the helper confirmed by reading `carry`.
- STATE IN THIS TREE (read just now, not run): `first_frame` (session.rs:437-451) now bounds the wait with
  `session_open_cap` under the `SESSION_WELCOME` wait and returns `Broken::NoWelcome`; its doc comment names the case.
  `git blame` gives commit a3d150960 (2026-12-20, "the Welcome a node owes its session is bounded ..."), not present at
  master 465e3cd98 (`first_frame` count 0 there). So this finding looks FIXED on the wp/m9 line by that commit. I did not
  run a test of it.

## 2. `carry` had no shutdown arm
- Symptom: a requested shutdown (SIGTERM) was not honoured while `carry` waited for the Welcome, so the drain could not
  finish and the responder could not stop.
- How found: same reading of `carry` while porting the stop path; reported by the helper alongside item 1.
- STATE IN THIS TREE (read, not run): the same commit's `first_frame` adds `() = shutdown.requested() => Err(Ended::Stopped)`
  and its comment says "A stop is answered here too, because this is the only frame a Session waits for before it has
  anything to drain". If that was the only gap, it is fixed; I did not separately verify that the exchange loop's own
  shutdown handling (session.rs:500, 548) covers every other wait.

Assembly should confirm both against master with a test before calling them closed, and credit the TS work with finding them.
