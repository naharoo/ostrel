# 0276. The party that made a call cancels it from its own stream whatever the cancel rule says

- Status: Accepted. Amends [0076](0076-core-attachments-deadlines-cancel-and-stopping.md) ("every attach, status read and cancel applies the rule that governs it": a cancel the maker sends on the call's own stream no longer does) and [0038](0038-attach-and-cancel-by-creating-client.md) (the default cancel rule is no longer the only way a party may cancel). Amended by [0290](0290-the-role-of-a-party-to-its-call-is-call-role-and-standing-means-only-where-a-call-stands.md): the relation of a party to its call is named `CallRole`
- Date: 2026-12-13

## Context

A party on a public listener whose op sets an `idempotency.scope` that evaluates to empty for it (a scope keyed on `client.id`, for a caller with no client) is anonymous to the cancel rule, so a `Cancel` frame it sent on the stream of its own call was refused as for any anonymous party and the call it made kept running ([§17](../spec/17-cancellation-detach-attach.md)). The cancel the node makes when a streaming caller leaves already did not depend on the rule ([ADR 0165](0165-every-path-that-names-a-call-by-its-id-applies-the-listeners-expose-to-the-calls-op.md) says the stream was opened through the listener's check). Whether the party that made a call may always cancel it from its own stream was a product decision, which the maintainer took on 2026-12-13 (decision 13 of M4).

## Decision

1. **The party that made a call may always cancel it from its own stream, independent of the cancel rule.** Holding the call's own stream is stronger evidence of being the party than any scope key, so this weakens no security guarantee.
2. **It authorises only the `Cancel` frame of the stream of the call the party's admission created.** The frame names no call: it is the stream's. A caller that joined a call by its idempotency key made no call, an attachment made none, and each is judged by the rule as before. The standalone cancel by call id, the cancel by key and every cancel from another stream still ask the rule.
3. **The use case says what the party is to the call.** The in-stream cancel carries `Standing::MadeTheCall` for the `Invoke` stream of an admission that created the call (`AdmittedCall.attached` is false) and `Standing::Attached` for an `Attach` stream and for an `Invoke` that joined a call. A cancel of the maker is made on the call of the stream by the Client that made it, as the record keeps it; the party is still the one the admission identified.

## Consequences

- A caller with no cancel scope can cancel the call it made; the row of `DEFERRED.md` that listed it is closed.
- The narrowness is enforced where the standing is set (the two streams) and tested at three levels: the core with a rule that refuses the party, the edge with the standing each stream sends, and the other cancel forms with an anonymous party. A mutation that gives every stream the maker's standing fails the attachment, the joined-call and the core tests.
- The core does not check that the record names the party: the stream is the proof, and a stream names only its own call.
