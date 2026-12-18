# 0570. The result a call keeps is sealed where it is written and opened where a party is answered with it

- Status: Accepted. Amended by [0579](0579-a-result-whose-key-is-refused-ends-its-reporting-attempt-a-stale-attempt-is-never-delivered-a-resent-sealed-item-keeps-its-envelope-and-a-stored-result-asks-for-its-key-again.md)
- Date: 2026-12-16

## Context

A Responder's response and the `payload` of a declared error are user data the Backend must hold only as envelopes,
and so are the answers a Dedup Record caches. The result is written in one place, after the contract has checked it,
and every party that is answered with a result (a caller waiting on its call, a duplicate that attached to it, a
re-attach, the branches of a Broadcast) reads it through one place. The spec names the associated data
(`call_id`, `op_id`, purpose, `seq`) and the purposes `result` and `app_error`, and says a declared error's `type`,
`retryable` and `message` stay readable, but not what a call is when its result cannot be sealed or opened.

## Decision

- The response is sealed with purpose `result` and a declared error's `payload` alone with purpose `app_error`, in
  `complete_attempt` after validation and before `Backend::complete`, for the call the attempt belongs to. A
  failure, a cancel acknowledgement and a response a contract refuses carry no payload and ask for no key. An empty
  response is sealed too (an envelope is never empty); an empty stored payload is read as none.
- A key the provider cannot give yet records nothing and answers the Responder to deliver the result again
  (`ResultRefused::KeyUnavailable`, which is `DELIVER_AGAIN`), because the attempt is still running and its
  deadline bounds the repeats. A key the provider refuses ends the call `INTERNAL` with detail code
  `KEY_UNAVAILABLE` through `resolve` of the call, and the Responder is told its result was accepted: delivering
  it again would be refused again, and the result is never stored in the clear.
- The result is read through `Attachments`, the one reader of `Backend::result` and of `branch_results`: the
  response, the declared error's payload and the branch payloads are opened with the call id of the call the result
  belongs to. A cached dedup answer is the stored result of the call that produced it, and a duplicate attaches to
  that call, so it opens for every duplicate with the associated data it was sealed with and needs no second copy.
- A result that cannot be opened is told to the party as an `INTERNAL` outcome with the detail code of the
  failure (`PAYLOAD_CORRUPT` for an envelope of another call, op or purpose, or bytes in the clear; `KEY_UNAVAILABLE`
  for a key that cannot be had), keeping the `executed` and the attempts the call ended with, with no payload; a
  branch that cannot be opened is told the same way. The call's record is not changed: it ended, and the next read
  tries again.
- A declared error's encoded size counts against `max_cached_result_bytes` with the envelope in it, so an op that
  encrypts caches a little less than the limit says.

## Consequences

An answer a node cannot read is visible to the party and to the operator, and a swapped or rebound answer is never
delivered as another call's. The Responder of a call whose provider is refusing is not asked to try again. The
parties that never read a payload (the control API's call detail, a cancel that shows the call's state) are not
changed and show no payload of either kind.
