# 1019. The TypeScript conformance driver answers what its runtime has not built as an unknown command, and takes the safer reading where the vocabulary is open

- Status: Accepted. Amended by [1028](1028-the-corrections-of-adrs-1001-1019-1042-and-1044-are-recorded-here-and-not-in-place.md): the runtime has gained what the ADR waited for
- Date: 2026-12-19

## Context

The driver in `sdks/ts/conformance` was written from `sdks/conformance/vocabulary.md`, `PROTOCOL.md` and the scenarios alone. The vocabulary lists commands for streams, broadcasts and the responder that the runtime of this package did not have when the driver was written, and it names no answer for a command that is listed and unsupported. It is also open in a few places.

## Decision

A command the runtime has not built is answered `err` with kind `unknown_command` and a message that names what is not built; it is never answered with a success and never ignored, so that a scenario that needs it fails at its first step and a reader sees why. A `trace` argument is accepted and the command runs without it: the runtime has no trace propagation, and the scenario that reads the header fails on the missing field instead of being skipped.

Where the vocabulary is open the driver takes the reading that cannot make a scenario pass that should fail:

- A refusal before anything is sent (an op that does not parse, a timeout out of range, an empty key, an unreadable argument, an unknown name, a cancel reason over 256 characters) is `err` kind `argument` for every command, `call` and `start` included.
- A call that ends before it is running (`start`) is answered `{"ended": <completion>}`, with the failure as the completion; the `err`-with-a-failure form of the vocabulary's list of kinds is not used, because the two cannot be told apart from what the runtime reports.
- `attach` answers `ended` with the completion where the node had decided the call already, and `ended` with the failure where the attach could not be made.
- An empty `key` is refused as an argument, and a `key` with `dedup` `request` is sent in the header and the call may be submitted again.
- A jitter `draw` is applied as `floor(draw * window)` to the window of each back-off.
- `waits` lists only the names with a count above zero, so that an absent `ended` means that no timer of the name ended.
- The manual wall clock starts at 2030-01-01T00:00:00Z, which is where the deadlines of the scenarios are given from.
- The `raw_*` and `echo` commands of the harness's own `selftest` scenarios are not part of the vocabulary and are not implemented; the selftest proves the runner against its own driver.

## Consequences

Every scenario the runtime cannot pass fails visibly and names the missing piece; the report of the work package lists them. What would change this: the vocabulary naming an answer for an unsupported command or settling one of the points above, and the runtime gaining streams, broadcasts, the responder and trace propagation, after which the matching branches of the driver are replaced by the real ones.
