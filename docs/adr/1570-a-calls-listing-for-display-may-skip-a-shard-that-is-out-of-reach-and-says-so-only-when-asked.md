# 1570. A calls listing for display may skip a shard that is out of reach, and says so only when asked

- Status: Accepted
- Date: 2026-12-30

## Context

`Backend::calls` of a sharded Backend reads every shard and fails when one does not answer. Four callers rely on that: the breaking-change check of a contract push, the check that a contract deletion finds no live call, the bulk cancel of an operator, and the wake of the calls waiting for an op. A list with a shard's calls missing would let a contract lose an op in use, leave calls uncancelled and report success, or leave a waiting call undispatched.

The control UI, which only shows the list, failed whole while one shard was down, so an operator saw no calls at all while the calls of the shards that were up still ran. Nothing in the answer could tell a short list from a complete one.

## Decision

`Backend::calls` is unchanged. A second method, `Backend::calls_shown`, answers a `CallsShown`: `Complete` with the page, or `Partial` with the page and the indexes of the shards that did not answer, which are never empty. A Backend of one shard, and any Backend that does not override it, answers `Complete` from `calls`. The router of a sharded Backend skips a shard only when its failure is `NotExecuted` or `Ambiguous`, a read that was not answered; any other failure fails the listing, and so does the home shard, whatever its failure. No listing that is acted on reads `calls_shown`.

`GET /calls` answers the whole list or fails as before. With `partial=allow` it reads the display listing and answers `incompleteShards`, the indexes of the shards whose calls are missing, which is `[]` when every shard answered. The member is absent without the parameter, so a client that does not know it is never given a partial list; any other value of the parameter is refused. The UI reads with the parameter and says "This list is incomplete: shard 1 did not answer." on the Calls page and on the Overview, for every page of the listing and every filter, and the cancel dialog says that the cancel needs every shard.

Each page asks every shard again after the cursor, and the cursor names the shards that an earlier page did not get an answer from: a page's `incompleteShards` are those and the shards that do not answer it. A shard that comes back is listed again from the next page on, and the warning stays for the rest of the listing, because the calls of that shard before the cursor were never shown; restarting the listing, which a new filter does, forgets it. The cursor of a listing that missed no shard is the plain call id; a cursor that names a shard the deployment does not have, or a list that is not shard indexes, is refused as invalid.

## Consequences

A shard down no longer blanks the Calls page, and the page never passes a short list for a complete one. The count totals of `/counts` are left as they were, summed only when every shard answers. The listing costs nothing more when every shard answers.

## Alternatives considered

- Always-present `incompleteShards`, with the partial list as the default: a client that ignores the member is misled, which is what the parameter prevents.
- Changing `Backend::calls` to return the partial answer: the four callers above would need to learn to refuse it, and one that did not would act on a list that lacks calls.
- Naming the shards in a separate request: the answer could differ from the list it describes.
