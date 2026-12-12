# 0241. The Backend names the streaming calls of a node, and a call leaves every node in the step that ends it

- Status: Accepted
- Date: 2026-12-12

## Context

[§22.2](../spec/22-clustering-reapers.md) has the `NodeLease` handler find "every streaming call in `calls:node:{node}`" and resolve each `STREAM_INTERRUPTED`, then delete the set; [§21.3](../spec/21-backend-redis.md) says which steps add and remove the members. The port ([§19.3](../spec/19-backend-abstraction.md)) has no method that reads the set, so no handler can, and the memory Backend has no such set at all.

## Decision

1. **A new method**: `streaming_calls_of(node_id) -> Vec<CallId>`: the streaming calls (request-stream, stream-request, channel) that are not terminal with a party on the node, by call id ascending. It reads and changes nothing; an unknown node, and a node no call names, answer an empty list. It takes no page: a node holds the calls of its own connections, which `node.max_connections` and the per-op `max_in_flight` bound.
2. **A party** is the node named in the call's record as the node holding the caller's stream (`caller_node`, from admission; none when empty), and the node of every attempt that has not ended, as the attempt is leased to it now. A re-homed attempt (`progress`) names its new node alone; one re-homed to the caller's node puts the call in that node's answer once.
3. **A call leaves every node in the step that ends it** (any terminal transition), so what a reaper reads for a node that died drains as it ends each call. The set is therefore never deleted by the handler: [§22.2](../spec/22-clustering-reapers.md)'s "deletes the set after processing" is what the ending of each call already did, and a call that is not ended (a resolve that was `Stale`) is not in need of the deletion either. This amends nothing the maintainer wrote; the handler has one step fewer.
4. **Redis** keeps the sets as [§21.3](../spec/21-backend-redis.md) says (`P calls:node:{node_id}`): `admit` adds the caller's node of a streaming call (it stores it as the call's `caller_node` field), `claim` and `progress` reconcile the call with the nodes of its attempts, and the step that ends the call removes it from every node it is in. The nodes a call is in are the JSON list in its `stream_nodes` field, so the node an attempt left is found without reading the sets. The method reads the set with `SMEMBERS` and sorts. **Memory** keeps no index: the answer is derived from the calls, which hold each node they name until they end, so it cannot drift from them.
5. The method exists on every implementation of the port: the adapters, the decorators (faults, metering, taps, chaos) forward it, and the test fakes derive it as the memory Backend does or refuse it.

## Consequences

- The `NodeLease` handler of the core needs one read and one resolve per call; nothing to delete.
- A node with many streaming calls answers them in one reply; a page can be added when a node can hold more than a reply can carry.
- Memory's read scans the calls: it is for `ostrel dev` and tests, which hold few.

## Alternatives considered

- *A method that reads and deletes the set.* A node that dies between the read and the resolves would lose the calls it had not resolved; reading and letting each end remove its call is safe to repeat.
- *An index in memory like Redis's.* A second copy of a fact the calls hold, which every terminal transition of every kind of call would have to keep right.
