# 1501. A slot is the first ten bits of a key hash, and a call id carries the slot of its keys

- Status: Accepted
- Date: 2026-12-27

## Context

A Backend of several shards must find the shard of a call from its call id alone, and the shard of a key from the key. The call id is `c_` + UUIDv7 ([glossary](../GLOSSARY.md): Call), whose random tail has bits to spare.

## Decision

A slot is the first 10 bits of the SHA-256 hash of a key (`Slot::of_key`, `Slot::of_key_hash`). The slot of a call is written into its call id: the two high bits in the low two bits of byte 8, which keep the RFC 4122 variant, and the eight low bits in byte 9. A call id generated without a key carries the home slot, slot 0. A slot map assigns the slots to shards as contiguous ranges, shard `slot * N / 1024` for N shards from 1 to 1024; the designated shard is the shard of slot 0.

## Consequences

A call id still sorts by time and stays a valid UUIDv7. Any node finds the shard of a call without a lookup. Ten bits of the random tail of the id are spent on the slot.

## Alternatives considered

A lookup table from call id to shard was rejected: it is shared state that has to be as available as the calls.
