# 0279. A user attribute a protobuf `Value` cannot hold exactly rejects the call

- Status: Accepted. Confirmed by the maintainer on 2026-12-13 (decision 14 of M4). Superseded by [0637](0637-a-users-attributes-reach-a-responder-typed-and-a-64-bit-integer-exactly.md)
- Date: 2026-12-13

## Context

The user of a call reaches the Responder in `Invocation.user` as an `Identity` whose `attributes` is a `google.protobuf.Struct`. A `Value` holds a number as a double, so an integer attribute (a mapping such as `claims.uid`) beyond what a double holds exactly reached the Responder as a different number, with no error: a Responder acting for the wrong user id is the worst outcome available.

## Decision

1. **A call whose user holds an integer attribute that a double cannot hold exactly is rejected**: `REJECTED/INVALID_ARGUMENT`, `executed: NO`, `detail_code: USER_ATTRIBUTE_NOT_REPRESENTABLE`, the detail naming the attribute (the name is the operator's own, never a value of the token). With several such attributes the first by name is named, so that the answer does not depend on an order.
2. **What is exact is decided by the round trip**, not by a bound. An integer is held exactly when converting it to a double and back gives the same integer: every integer of magnitude up to 2^53, and the larger ones a double has a place for (2^60 is held; 2^60 + 1 and `i64::MAX` are not). Refusing everything above 2^53 would refuse values that arrive intact, and the tests pin both sides of each edge (2^53, 2^53 + 1, -2^53, -2^53 - 1, 2^60, 2^60 + 1, `i64::MAX`, `i64::MIN`).
3. **It is a true rejection.** The identity is built while the call is made ready (`new_call`), before `admit` and so before any write to the Backend: nothing is created. A test shows the Backend receives nothing and holds no call.
4. A text, a boolean and a list of texts are never refused, whatever they look like.

## Consequences

- A user whose id is a snowflake-style integer beyond 2^53 cannot be called on behalf of until attributes are carried in a type that keeps integers; `DEFERRED.md` holds that row. A refused call is a visible failure the operator can find, where a wrong id was not.
- `USER_ATTRIBUTE_NOT_REPRESENTABLE` joins the detail codes of [§12](../spec/12-outcomes.md) and `ostrel_proto::detail_code`.
