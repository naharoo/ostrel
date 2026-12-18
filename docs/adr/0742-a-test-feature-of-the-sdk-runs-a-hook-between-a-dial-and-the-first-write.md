# 0742. A test feature of the sdk runs a hook between a dial and the first write

- Status: Accepted
- Date: 2026-12-18

## Context

A call started as its connection breaks is sent again on a fresh connection and served once ([ADR 0639](0639-the-sdk-owns-the-connection-under-its-generated-client.md), [ADR 0675](0675-a-request-the-connection-handed-back-or-never-made-is-unwritten-and-is-sent-once-more-on-a-fresh-connection.md)). The window is the one between the dial and the first write of the request, which `transport_test` reaches by holding the tasks that drive a connection. An end-to-end scenario with a real client and a real node has no way into that window: the `Proxy` of `ostrel-e2e` can cut a connection, but not at the moment the client has dialed and not yet written.

## Decision

`ostrel-sdk` has a feature `test-hooks`, off in every release build and on in a test build. With it, `Client::connect_with_hooks(config, time, hook)` makes a client whose channel awaits `hook` after each connection it dials and before the request that needed it is written. The hook is an `AfterDial`, given a `DialedConnection` whose `until_closed` answers once the client has seen that connection closed. A hook that cuts the connection at the proxy and awaits `until_closed` therefore makes the break land between the dial and the first write, as a condition and not as a race: the request then finds the connection closed, is handed back unwritten, and is sent again on a fresh connection.

The channel awaits the hook before it publishes the connection, and the dial lock stays held meanwhile: a request that starts while the hook holds a new connection waits for the hook, so that nothing can be written on the connection before the hook ends. A connection the hook saw close is published closed, and the request that asked for it finds that and dials again.

The seam is in the sdk and not in the `Proxy` because the window is the sdk's own: only the sdk knows when its dial ended.

## Consequences

`ostrel-sdk`'s own tests show the seam: a call, keyed or not, whose first connection is cut between its dial and its first write is served once by the node over a second connection, and the node had received nothing when each hook call ended. The end-to-end scenario through a real node is written by the scenario package of M8, with `ostrel-sdk/test-hooks` turned on in `ostrel-e2e`. A closed notification costs one `watch` channel per connection in a test build and nothing in a release build.

## Alternatives considered

A hook in the `Proxy` that cuts on the first byte of a client: it sees the first write after it was made, so it cannot place a break before it. Holding the connection tasks through the `Runner`, as the unit test does: `Runner` is not a part of the public client, and a hook is a smaller surface.
