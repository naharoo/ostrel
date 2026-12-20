# 1046. The corrections of ADRs 1001, 1019, 1042 and 1044 are recorded here and not in place

- Status: Accepted. Amends [1001](1001-the-typescript-sdk-counts-time-in-milliseconds-through-one-seam-and-a-manual-clock-counts-only-the-sleepers-that-are-asleep.md), [1019](1019-the-typescript-conformance-driver-answers-what-its-runtime-has-not-built-as-an-unknown-command-and-takes-the-safer-reading-where-the-vocabulary-is-open.md), [1042](1042-a-port-s-fixtures-are-found-at-a-path-the-matrix-knows-so-a-port-that-builds-them-and-leaves-its-row-in-the-register-fails.md), [1044](1044-the-fixtures-of-the-matrix-are-built-by-a-recipe-of-the-matrix-and-a-port-s-fixtures-are-a-program-of-their-own-beside-its-sdk.md)
- Date: 2026-12-20

## Context

Four accepted ADRs of this milestone state behaviour the code does not have. Three were overtaken by later work
of the same milestone and one was wrong when it was written. An accepted ADR that asserts something false is
worse than no ADR: the next reader builds on it.

## Decision

Each is corrected here, and the ADRs keep their text with this one named in their status, as ADR 0291 did.

- **1001 — wall time.** "Wall time is read once at the start and advanced by the monotonic reading, so a call
  deadline never moves with the system clock" describes `ManualTime`, which counts from a fixed start and moves
  with the clock a test advances. The runtime reads the system clock on every reading (`Date.now()`), as the
  Rust SDK does (`SystemTime::now()`), and a deadline it compares against does move with the system clock. The
  rest of 1001 holds: one seam, whole milliseconds, named waits, a manual clock counting only the sleepers that
  are asleep.
- **1019 — unbuilt commands and traces.** The ADR's own consequences named what would change it: the runtime
  gaining streams, broadcasts, the responder and trace propagation. All four have landed. No command of the
  vocabulary is answered `unknown_command` for being unbuilt; `unknown_command` now answers a command the
  vocabulary does not name at all, and a `trace` argument is propagated rather than accepted and dropped. The
  readings the ADR took where the vocabulary is open still hold.
- **1042 — what the stale-row check reads.** "The matrix checks them against the repository on every run" was
  true of one language only. The check read the fixture executables a gate builds, which are not committed and
  which only the Python build writes, so a row of TypeScript or Java could outlive its fixtures with every gate
  green. The check now reads what a port commits: the fixture sources under its tree, filtered by that tree's
  and its ancestors' ignore lists; whether the fixtures recipe names a script of that language; and any built
  executable. A stale row names the language and every sign of the port that contradicts it, rather than a role
  and a path.
- **1044 — drift between the recipe and the register.** "The two cannot drift apart without a failure" is now
  true, and was not: nothing read the recipe. The register is checked in both directions — a recorded gap shows
  none of the three signs, and a language with no row commits its fixture sources and has its line in the
  recipe — so a port that deletes its row and forgets the recipe fails in the register rather than in a cell.

## Consequences

A reader of 1001, 1019, 1042 or 1044 is sent here before building on them. The corrections of 1042 and 1044 are
the claims becoming true; those of 1001 and 1019 are the text catching up with code that is right.
