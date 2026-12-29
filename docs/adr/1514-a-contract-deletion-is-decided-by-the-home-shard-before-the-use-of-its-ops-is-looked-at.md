# 1514. A contract deletion is decided by the home shard before the use of its ops is looked at

- Status: Amended by [1516](1516-a-contract-deletion-closes-its-ops-to-admission-on-every-shard-before-it-looks-for-their-calls.md): the use check is no longer a race with admission
- Date: 2026-12-28

## Context

A contract is stored on the home shard while its ops are called on every shard.

## Decision

`delete_contract` answers an unknown package as invalid, a moved sequence as a mismatch and a deleted contract as unchanged from the home shard first. Only a contract that stands at the expected sequence is checked for ops with live calls on the shards, and refused as `InUse`. The check and the deletion were two steps, so a call admitted between them could outlive its contract; 1516 closes the ops to admission on every shard before the check.

## Consequences

The answers of the trait text hold across shards; the atomicity of the use check is given by 1516.
