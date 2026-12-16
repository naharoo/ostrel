# 0387. The diff route runs the breaking-change rules from the revision it is against to the revision of its path

- Status: Accepted. Amended by [0398](0398-the-diff-treats-every-op-of-the-revision-it-is-against-as-in-use.md), [0399](0399-a-read-that-fails-internally-logs-its-cause-and-an-uncomparable-revision-is-a-conflict.md)
- Date: 2026-12-14

## Context

`GET /contracts/{pkg}/revisions/{n}/diff?against={m}` has two revisions and the spec does not say which is the
old one.

## Decision

The route reports what a push of revision `n` over revision `m` would be checked for: the old side is `against`,
the new side is the revision of the path. The answer names both (`revision`, `against`), a `compatible` flag
that is true when no rule breaks, `breaking` entries (`rule`, `path`, `detail`) and the `structural` changes of
[ADR 0386](0386-the-structural-diff-of-two-revisions-is-a-pure-function-of-their-descriptor-pools.md). No op is
taken as in use, since a diff is of history, so `RPC_DELETED` never appears. `against` is required and is a
revision number; `cursor` and `limit` are refused; a revision either side cannot read is a 404, and `n == m` is
allowed and empty. A revision whose ops do not read under the node's config cannot be run through the rules
and is a 503 that does not say why; the cause stays in the node.

## Consequences

The same two numbers swapped give the other direction, so a removal of a field is breaking one way and an
addition is not the other.
