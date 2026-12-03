# 0025. Comment policy

- Status: Accepted
- Date: 2026-12-03

## Context

Coding agents tend to write comments that restate code, narrate changes to a reviewer, or reference documents by section number. Such comments go stale, and references like "§13.5" break when documents are reorganised (as in [0020](0020-documentation-layout.md)). The project needs a mechanically reviewable rule that stays true under refactoring.

## Decision

A comment is allowed only when it states something the code itself cannot express:

- a non-obvious invariant or constraint;
- a deliberately surprising decision and why it was made;
- a workaround and its reason.

First try to make the comment unnecessary: rename, extract a well-named function, or introduce a type.

Hidden behaviour is explained once, at its definition site. Callers never re-explain it. If a caller seems to need a comment about a callee, fix the callee's name or its doc instead.

Forbidden:

- comments restating what the code does;
- narrating the change or the reasoning to a reviewer ("updated to …", "this fixes …");
- self-evident section markers;
- ephemeral references: spec section numbers (§13.5), bullet or list positions, ADR, milestone or work-package numbers, line numbers, or anything whose meaning breaks when a document is reorganised.

When anchoring to the spec, use its stable names: outcome codes (`RESPONDER_LOST`), registry rule codes (`ALO_REQUIRES_UNARY`, `FIELD_DELETED`), config keys and glossary terms.

The same rules apply to rustdoc prose. No lint-driven boilerplate docs; `missing_docs` is intentionally not enabled.

**Exception.** Backend conformance catalogue codes (F1, F2, …) and registry semantic and breaking-change rule codes are immutable, append-only identifiers: never renumbered or reused, and retired codes stay retired. They may appear in conformance test names, for example `f28_group_max_in_flight_enforced_across_parallel_claimers`.

## Consequences

- Code has few comments, and each one carries information that would otherwise be lost.
- Reorganising the spec or ADRs never invalidates comments in code.
- Public items may lack rustdoc where the name and types say enough.
- Conformance and rule codes must be managed as a registry: a code, once published, is never reassigned.
