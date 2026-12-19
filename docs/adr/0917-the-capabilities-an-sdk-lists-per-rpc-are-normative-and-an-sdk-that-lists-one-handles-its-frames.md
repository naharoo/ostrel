# 0917. The capabilities an SDK lists per rpc are normative, and an SDK that lists one handles its frames

- Status: Accepted
- Date: 2026-12-19

## Context

An SDK lists the optional protocol features it uses in `Hello.capabilities` and in the `ostrel-capabilities` metadata of every rpc; a node gates only `streams`, and requires the lists to match exactly where it reads them ([ADR 0237](0237-a-node-reads-the-protocol-and-the-capabilities-of-its-clients-and-gates-only-streams.md)). The Rust SDK lists a different set per kind of rpc, and [§30.9](../spec/30-sdks-codegen.md) names the capabilities but not what each rpc lists. A port that lists more than it handles breaks a peer that trusts the list ("a feature is used only if both sides list it"), and one that lists less loses a feature silently.

## Decision

The lists of the Rust SDK are the lists of every SDK, in these rpc kinds:

| Rpc | Capabilities listed |
|---|---|
| `Invoke` of a call whose stream is read for one result, `Attach`, `Cancel`, `GetCall` | `attach`, `cancel_by_key`, `moved`, `progress` |
| `Attach` or `Invoke` of a handle that follows a Broadcast's branches | `attach`, `broadcast`, `cancel_by_key`, `moved`, `progress` |
| `Invoke` of a streaming call | `streams` |
| the Session rpc, and `Hello.capabilities` | `drain_ack`, `progress`, `resume`, `streams` |

An SDK lists a capability if and only if it handles every frame the capability enables. A harness scenario of package 9b asserts each list as a set for every rpc kind. §30.9 records the table.

## Consequences

A node and a peer can rely on a list. A port that cannot yet handle a capability leaves it out of its lists and says so in its documentation; it never lists it to pass a scenario.
