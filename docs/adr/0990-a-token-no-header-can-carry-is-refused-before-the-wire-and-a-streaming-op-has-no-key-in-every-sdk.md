# 0990. A token no header can carry is refused before the wire, and a streaming op has no key, in every SDK

- Status: Accepted
- Date: 2026-12-19

## Context

Two behaviours of the callers were checked against the Rust SDK while the Python SDK was built, so that the four SDKs are indistinguishable from outside, and both came back identical. They are written down so the next port need not derive them and a change that makes one diverge has something to fail against.

## Decision

- **A token that holds bytes no header may carry.** The caller refuses the rpc locally, with the status `INVALID_ARGUMENT` ("the access token is no metadata value") and nothing is written. The call reports it as an interruption before acceptance: `UNAVAILABLE` with `executed` `UNKNOWN`, the same as any status an rpc ends with before `Accepted`. It is not an `UNAUTHENTICATED` and the token is not renewed for it, since the gateway never saw it. Rust refuses in `identified`, Python in `metadata.identified`.
- **An empty key on a streaming op does not arise.** A streaming op has no key, no `start`, no `attach` and no progress observer, and a contract that gives one a key or a Broadcast dispatch is refused at generation. There is therefore no outcome for it to map, and a runtime that receives such an op declared by a hand-written stub is not asked to define one.

## Consequences

A future change to either behaviour in any SDK is a divergence the cross-language matrix and the Python tests of `metadata.identified` fail against. Nothing is added to the wire.
