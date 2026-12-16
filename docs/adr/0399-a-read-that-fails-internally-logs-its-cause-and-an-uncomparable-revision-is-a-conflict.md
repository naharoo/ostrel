# 0399. A read that fails internally logs its cause, and an uncomparable revision is a conflict

- Status: Accepted. Amends [0387](0387-the-diff-route-runs-the-breaking-change-rules-from-the-revision-it-is-against-to-the-revision-of-its-path.md)
- Date: 2026-12-15
- Relation: Amends [0387](0387-the-diff-route-runs-the-breaking-change-rules-from-the-revision-it-is-against-to-the-revision-of-its-path.md)

## Context

The Admin API reads mapped a Backend failure that is not the caller's to `Internal` with the text `{what} could not be read` and dropped the error, though the doc comment said the cause stays in the node: it stayed nowhere, so an operator who saw a 500 had no line to read. The diff answered a revision whose ops do not read under the node's config as a 503, which tells a client to retry a condition that lasts until the config changes ([ADR 0387](0387-the-diff-route-runs-the-breaking-change-rules-from-the-revision-it-is-against-to-the-revision-of-its-path.md) says 503). A read of one record the Backend refused was reported as a cursor nobody sent.

## Decision

Every read that fails as `Internal`, and a diff that cannot read a revision, logs ERROR `an Admin API read failed` with the field `read` (the read's name) and `error` (the error and every error under it) before it is mapped; the response carries no cause. A diff over a revision that does not read answers 409 `urn:ostrel:control:conflict` whose detail is `revision {n} does not read under this node's config, so it cannot be compared`, naming the older or the newer revision as the one that failed. A Backend that refuses a read of one record (a call, an op, a dedup record, a revision) answers 400 `the Backend refused to read {what}`; only a listing blames the cursor.

## Consequences

A 503 from the Admin API means again only that the Backend did not answer. `ReadError` gains `Conflict`, which the problem mapping answers 409.
