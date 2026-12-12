# 0237. A node reads the protocol and the capabilities of its clients, and gates only `streams`

- Status: Accepted. Amends [0079](0079-grpc-edge-for-responders.md)
- Date: 2026-12-12

## Context

[§30.9](../spec/30-sdks-codegen.md) says a feature is used only if both sides list it, and [§23.1](../spec/23-edge-grpc.md) has every RPC carry `ostrel-capabilities` and every `Hello` carry `protocol` and `capabilities`. [ADR 0079](0079-grpc-edge-for-responders.md) decided that `Hello.protocol` is not checked, because the RPC's path names the protocol, and a node reads the capabilities of a caller only to decide which optional frames to send it. Streams are the first feature a caller or a Responder can use that a node must refuse without it, and M3 decision 2 says the gate is built now, while nothing is deployed, and gates `streams` only.

## Decision

**A `Hello` whose `protocol` is not exactly `ostrel.gateway.v1` is refused** with `INVALID_ARGUMENT` before the Session is opened, with a detail naming the protocol it read and the one the node serves. An empty `protocol` is another. This amends the sentence of ADR 0079 that left it unchecked: the path names the service, not what the peer believes it is speaking, and a `v2` peer that reached a `v1` node by its path would be served with frames it reads differently. The refusal is the shape of the other refusals of a `Hello` (a protocol violation).

**A node reads the capabilities of a caller from `ostrel-capabilities` on `Invoke`, and of a Responder from `Hello.capabilities`.** A caller lists a capability when a comma-separated entry of any such header equals it exactly after the whitespace around the entry is trimmed; a Responder lists it when an element of `Hello.capabilities` equals it exactly, with no trimming. The Session keeps whether its Responder lists `streams` for as long as it lives, and re-binding a registration on a resume is judged by it as a new `Register` is.

**Only `streams` gates anything that exists today.** The refusals, in the order they are made:

- a call to a streaming op (any of the three patterns) from a caller that does not list `streams` ends `REJECTED/UNSUPPORTED`, executed `NO`, with the detail `the {pattern} exchange pattern needs the caller to list the streams capability`, after the op is found and exposed to the caller (so an unknown op is still `NOT_FOUND` and nothing is learned about ops the caller may not see) and before the semantics check;
- a `Register` of a streaming op from a Responder that does not list `streams` is refused `RegisterFailed{UNSUPPORTED}`, with the violation `{op}: the {pattern} exchange pattern needs the responder to list the streams capability`.

`UNSUPPORTED` is the reason [§23.2](../spec/23-edge-grpc.md) already has for an exchange pattern a party cannot be served; no `RejectReason` is added. A rejection carries no `detail_code` today and this one does not either: what tells a missing capability from a node that does not serve streams yet is the detail, `the {pattern} exchange pattern is not supported yet` being the other.

**`streams` is not listed in `Welcome.capabilities` yet.** A node lists it once it serves streaming calls, which is M3e. Until then a caller or a Responder that lists `streams` gets the refusal that exists, `the {pattern} exchange pattern is not supported yet`, unchanged. Every frame and op that exists today is served as before whatever a caller or a Responder lists, empty, partial or full.

## Consequences

- A responder or caller of a later release that lists `streams` can already be told the truth: the node does not serve it yet.
- An SDK that sends `v2` in its `Hello` learns it at the `Hello`, not by a frame it cannot read.
- M3e lifts the "not supported yet" refusal and lists `streams` in the `Welcome`; M3f's SDK lists it in `ostrel-capabilities` and its `Hello`.

## Alternatives considered

**A new `RejectReason` for a missing capability.** Rejected: `UNSUPPORTED` already says that a party cannot be served an exchange pattern, and the detail says why.

**Distinguishing the two refusals by a `detail_code`.** Rejected here: no admission rejection has one, and adding the first for one pair of refusals that both disappear when M3e lifts the second would be a wider change than the gate.
