# 1014. A result the responder sends again is the bytes it first sent, and the response and the declared error are not encoded again

- Status: Accepted
- Date: 2026-12-20

## Context

A result the node did not take is sent again after a `ResultAck` asking for it, and after a reconnect that resumes the attempt. Encoding the response or the declared error of the op a second time would hand the node different bytes for one attempt wherever an encoder is not deterministic (map fields, unknown fields, a user's own `encode` of a declared error), and the node and the caller would then hold two answers for one call.

## Decision

The handler's answer is turned into bytes once, when the attempt ends: `Handled` carries the payload of a response and the type name and payload of a declared error already encoded, and `Reported` keeps those bytes. Every sending of the result, the first and each later one, is built from them (`resultOf` in `responder/reported.ts`); nothing in the resend path calls an encoder. A declared error that does not encode ends the attempt as a failure the op does not declare, once.

## Consequences

The resend path has no seam through which a serializer could be called again, so there is no injection point to add. The test for it counts the calls of the op's `encode` through a declared-error encoder that returns different bytes on every call, and asserts one call and an identical result on the second sending ("is sent again with the bytes it was first sent with, the declared error not encoded again"). It passed at its first run, because the code already kept the bytes; it pins that. Items of a stream are written once from the outbox and are not resent after a reconnect, because the node ends a stream of a session that was lost.

## Alternatives considered

- Keeping the response message and encoding it per sending: costs a second encoding and risks different bytes.
