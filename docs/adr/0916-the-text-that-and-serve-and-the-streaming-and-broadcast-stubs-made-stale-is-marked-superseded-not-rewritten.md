# 0916. The text that and_serve and the streaming and Broadcast stubs made stale is marked superseded, not rewritten

- Status: Accepted. Amends [0084](0084-rust-sdk-responder-runtime-and-handler-trait.md) and [0081](0081-rust-codegen-protoc-gen-ostrel.md)
- Date: 2026-12-19

## Context

Two decisions of the Rust SDK say what the code no longer does. [ADR 0084](0084-rust-sdk-responder-runtime-and-handler-trait.md) says a responder holds one registration per Session, which [§30.7](../spec/30-sdks-codegen.md)'s `and_serve` made untrue ([ADR 0087](0087-one-session-for-every-contract-a-responder-serves.md) amended its Session paragraph, and a program now declares several registrations on one builder and one Session). [ADR 0081](0081-rust-codegen-protoc-gen-ostrel.md) decision 6 refuses a streaming exchange pattern and a Broadcast dispatch because the caller runtime offered neither; the runtime now offers both, and the generator emits the streaming and Broadcast stubs the golden holds. A port reads these ADRs to learn what to port, and decision 6 would tell it to refuse what it must emit.

## Decision

Accepted ADRs are immutable but for their Status line, so the Status lines of 0084 and 0081 and their index rows gain "Amended by 0916", and this decision records the truth: a responder program declares one registration per contract and all of them share one Session (ADR 0087, §30.7); the generator of every language emits stubs for the streaming patterns and Broadcast dispatch, and refuses a stream with an idempotency key and a Broadcast on a stream, as [§30.6](../spec/30-sdks-codegen.md) says. Decision 9 of ADR 0081 (`lang=java|ts|python` is refused as unsupported) is replaced by the dispatch of package 9c. The stale comment in the fixtures' build script goes with the move of [ADR 0910](0910-the-example-contracts-live-in-proto-examples-which-no-language-owns.md).

## Consequences

A reader finds the stale sentence marked, and the spec, which already says the right thing, is the text a port follows.
