# 1050. A driver refuses an argument its command does not list, with kind `argument`, and no longer ignores it

- Status: Accepted
- Date: 2026-12-20

## Context

`sdks/conformance/vocabulary.md` said that an argument a command does not list "is ignored". A driver that ignores an argument it does not know plays a scenario written for a primitive it has never implemented, and answers it `ok`: a missing feature passes as a passing port.

It happened on this branch. The Rust driver on `wp/m9` had no `began` for `asleep`, ignored the argument, completed the step and read 1, and the measurement built on that was wrong until the argument was refused.

## Decision

**This changes a normative sentence of `vocabulary.md`; it is a ruling of the maintainer's, not an implementation choice.**

Before:

> A command that is not listed here, or an argument a command does not list, is answered `err` with kind `unknown_command` (for a command) and is ignored (for an argument).

After:

> A command that is not listed here, or an argument a command does not list, is answered `err` with kind `unknown_command` (for a command) and with kind `argument` (for an argument), whose message names the argument and the command; `id`, `cmd` and `trace` are listed for every command.

The message is `` `x` is not an argument of `cmd` ``; several unknown arguments are named in backticks, sorted, and joined with `, `. A command the table does not name is still answered `unknown_command`; that answer is not pre-empted by one about its arguments. The `asleep` row is `wait`, `count`, `began`; there is no `armed` ([1048](1048-a-third-clause-on-asleep-for-the-result-retry-steps-was-proposed-measured-and-not-built-because-the-steps-assert-that-the-retry-timer-is-armed-on-every-port.md)).

The Java and Rust drivers each hold a table of the arguments of every command, and a test reads that table against the command tables of `vocabulary.md` and `PROTOCOL.md`, so a document that changes without the table, or a command added without a row, fails a test. The TypeScript and Python drivers are held to the same documents by tests of their own, so the four tables are pinned to one source.

## Consequences

- For a while the normative text and the thing it certifies disagreed: the TypeScript and Python drivers refused an argument before the sentence that defines the behaviour changed, and every port stayed green. The sentence had been outrun by the checks.
- A search of the tree for other statements of the old rule found this sentence alone. The search was proven against a planted sentence and against this one before it was trusted; a first version missed the known sentence, which wraps over two lines, and was replaced. The other hits are the rationale of the refusal in the driver comments, `ignored` as a Java pattern variable, and unrelated uses (an `Idempotency-Key` header on the HTTP edge, JSON unknown fields). On `wp/m9`, ADR 1019 says a `trace` argument is accepted; that holds because `trace` is in the envelope.
- All 125 shipped scenarios pass on the Rust and Java drivers with the refusal live, so none of them passes an argument its command does not list.
- A scenario that needs an argument adds it to the vocabulary and to the table in the same change.
