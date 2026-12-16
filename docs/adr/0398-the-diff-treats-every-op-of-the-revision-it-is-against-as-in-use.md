# 0398. The diff treats every op of the revision it is against as in use

- Status: Accepted. Amends [0387](0387-the-diff-route-runs-the-breaking-change-rules-from-the-revision-it-is-against-to-the-revision-of-its-path.md)
- Date: 2026-12-15
- Relation: Amends [0387](0387-the-diff-route-runs-the-breaking-change-rules-from-the-revision-it-is-against-to-the-revision-of-its-path.md)

## Context

[ADR 0387](0387-the-diff-route-runs-the-breaking-change-rules-from-the-revision-it-is-against-to-the-revision-of-its-path.md) runs the breaking-change rules with no op in use, so `RPC_DELETED` never fires: a revision that deletes every op of its predecessor answered `compatible: true` with an empty `breaking`, and the deletion appeared only under `structural`. A reader takes `compatible` to mean that a push of the revision would pass, which is false for a deleted op while a Responder serves it, something the route cannot know.

## Decision

The diff passes every op of the revision it is against as in use. The question the route answers is: would a push of `n` over `m` pass even if every op of `m` were in use. An op `n` deletes is `RPC_DELETED` in `breaking`, with the rule's own detail (the op was removed while it has live registrations or non-terminal calls), and `compatible` is false. The types only a deleted op reached are compared too, as they are for an op in use. `structural` still lists the deletion.

## Consequences

`compatible` is the worst-case answer and never claims more than a push would. A deleted op that nothing serves shows as breaking in a diff and passes a push; the detail says why it is breaking.
