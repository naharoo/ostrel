# 0925. A call is submitted again only when the contract marks it and a key is sent, whoever made the key

- Status: Accepted
- Date: 2026-12-19

## Context

Two SDKs read "a call with a header key is resubmittable" differently: one as "the op's contract marks it and the
key is non-empty", the other as "the op reads its key from the header and the key is non-empty". They differ for an
`AT_MOST_ONCE` op that takes an optional key in the header, called with a key the caller named.

§30.4 says a call is resubmitted only when the node can recognise the second submission, and that the contract marks
it: only a call of an `AT_LEAST_ONCE` op with a key source. The reason is in §14.6: the dedup record of an
`AT_MOST_ONCE` op is deleted when its call ends `RESPONDER_LOST`, `RESPONDER_FAILED`, a retryable `APP_ERROR`,
`UNAVAILABLE` or `INTERNAL`, so a resubmission after a break is a second execution nobody asked for, key or no key.
§14.2 makes the key of an `AT_LEAST_ONCE` header op required and says SDKs generate one and reuse it; it never says
the SDK may resubmit only a key it generated, and the node dedupes by the key it reads, not by who made it.

## Decision

A call is submitted again after a break before `Accepted` iff **both** hold:

1. the op's contract marks it: `AT_LEAST_ONCE` with a key source, which generated code states and a hand-built call
   asserts (`dedup` in the driver vocabulary); and
2. a key is there to send: a non-empty header key (named by the caller, or generated when the caller named none), or a
   key field of the request.

So a key the caller names on a marked op is exactly as good as a generated one: it is kept as it is, sent on every
submission with the same `client_request_id`, and the call is submitted again. A key on an unmarked op (an
`AT_MOST_ONCE` op, however it is keyed) never makes the call resubmittable; the caller gets the interruption with
`executed` unknown and may repeat the call knowingly. A marked op with no key to send (nothing named and nothing
generated) is not resubmitted either.

The Rust SDK already does this; the Java reading ("header-keyed and non-empty") resubmits an `AT_MOST_ONCE` call and
changes.

## Consequences

- The conformance suite pins each side with one answer and no `$one_of`:
  `a_key_the_caller_names_on_an_op_that_requires_a_key_is_kept_and_the_call_is_submitted_again_with_it` (a port that
  resubmits only generated keys fails), `resubmission_of_a_call_with_a_key_the_contract_does_not_deduplicate_on_is_none`
  (a port that resubmits on any non-empty key fails) and
  `a_header_keyed_call_that_names_no_key_is_not_submitted_again` (a port that resubmits without a key fails).
- Each counts the `Invoke` streams the node sees, which the node controls, so none of them is probabilistic: the
  accept-and-drop problem of ADR 0924 does not arise, because the node answers each stream itself.

## Alternatives considered

- Resubmit on any non-empty header key: gives an `AT_MOST_ONCE` caller a second execution after a break the
  contract says it must decide on, which weakens a delivery guarantee.
- Resubmit only generated keys: forfeits the guarantee for a caller that supplies a key the node would deduplicate.

## Note: the empty key

A header key that is present and empty never reaches the decision: the client refuses a call that names an empty key
before anything is sent (`REJECTED/INVALID_ARGUMENT`, `executed: NO`), so "non-empty" in the second condition is
guaranteed by construction. No scenario can reach the difference between "present" and "non-empty", and a mutation of
that check is unobservable, not unproven.
