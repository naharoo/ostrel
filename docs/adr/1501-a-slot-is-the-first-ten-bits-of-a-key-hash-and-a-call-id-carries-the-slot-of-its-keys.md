# 1501. A slot is the first ten bits of a key hash, and a call id carries the slot of its keys

- Status: Accepted
- Date: 2026-12-27

## Context

A Backend of several shards must find the shard of a call from its call id alone, and the shard of a key from the key. The call id is `c_` + UUIDv7 ([glossary](../GLOSSARY.md): Call), whose random tail has bits to spare.

## Decision

A slot is the first 10 bits of the SHA-256 hash of a key (`Slot::of_key`, `Slot::of_key_hash`). The slot of a call is written into its call id: the two high bits in the low two bits of byte 14 and the eight low bits in byte 15, which are pure random bits of a version 7 id. A version 7 generator fills the random tail from its start with a 42-bit counter (the locked `uuid` crate's `ContextV7`), 12 bits of random-a and 30 bits after the two variant bits, so that it ends at the end of byte 11, and orders the ids of one millisecond; bytes 12 to 15 are outside it, so the slot never costs that order. A call with an idempotency key gets a call id in the slot of the key's hash, so that the call and its dedup record are on one shard; a call without one keeps the random slot its generated id has, which spreads such calls over every shard. A slot map assigns the slots to shards as contiguous ranges, shard `slot * N / 1024` for N shards from 1 to 1024. The home shard, which holds what belongs to no call, is the shard of slot 0; the designated shard of a limit is another concept (the shard of the hash of the limit key).

## Consequences

A call id still sorts by time and stays a valid UUIDv7. Any node finds the shard of a call without a lookup. Ten bits of the random tail of the id are spent on the slot.

## Alternatives considered

A lookup table from call id to shard was rejected: it is shared state that has to be as available as the calls.
