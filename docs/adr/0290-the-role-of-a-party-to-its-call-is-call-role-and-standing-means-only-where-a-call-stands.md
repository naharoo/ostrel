# 0290. The role of a party to its call is `CallRole`, and `Standing` means only where a call stands

- Status: Accepted. Amends [0276](0276-the-party-that-made-a-call-cancels-it-from-its-own-stream-whatever-the-cancel-rule-says.md)
- Date: 2026-12-13

## Context

[0276](0276-the-party-that-made-a-call-cancels-it-from-its-own-stream-whatever-the-cancel-rule-says.md) names the relation of a party to its call `Standing`, with the values `MadeTheCall` and `Attached`. `Standing` is also the word of the spec for where a call stands (its state), so one word named two things. The code was renamed to `CallRole` after the ADR was accepted, and the Decision of 0276 was edited in place to say so, which an accepted ADR's Decision must not be.

## Decision

Wherever [0276](0276-the-party-that-made-a-call-cancels-it-from-its-own-stream-whatever-the-cancel-rule-says.md) says `Standing`, `Standing::MadeTheCall`, `Standing::Attached` or "standing" for the relation of a party to its call, read `CallRole`, `CallRole::MadeTheCall`, `CallRole::Attached` and "role". The glossary and the spec use `CallRole`. Nothing else of 0276 changes.

## Consequences

A reader of 0276 finds the words it was written with and, through its status, the name the code uses.
