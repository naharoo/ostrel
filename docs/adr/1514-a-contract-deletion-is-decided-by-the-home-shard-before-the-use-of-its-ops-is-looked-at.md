# 1514. A contract deletion is decided by the home shard before the use of its ops is looked at

- Status: Accepted
- Date: 2026-12-28

## Context

A contract is stored on the home shard while its ops are called on every shard.

## Decision

`delete_contract` answers an unknown package as invalid, a moved sequence as a mismatch and a deleted contract as unchanged from the home shard first. Only a contract that stands at the expected sequence is checked for ops with live calls on the shards, and refused as `InUse`. The check and the deletion are two steps: a call admitted between them can outlive its contract. This is deferred (see the deferral list); admission reads the contract on the home shard and refuses a call of a deleted one.

## Consequences

The answers of the trait text hold across shards; atomicity of the use check is left open.
