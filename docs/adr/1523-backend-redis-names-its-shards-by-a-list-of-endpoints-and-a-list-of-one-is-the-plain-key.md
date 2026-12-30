# 1523. `backend.redis` names its shards by a list of endpoints, and a list of one is the plain key

- Status: Accepted. Amended by [1575](1575-a-shard-of-backend-redis-sets-what-identifies-and-connects-to-it-and-the-protocol-options-stay-the-clusters.md)
- Date: 2026-12-28

## Context

A Redis of several shards needs several URLs, each a secret ([§7](../spec/07-configuration.md)), in an order that is the shard index.

## Decision

`backend.redis.shards` is a list of entries each with one of `url_env` or `url_file`, refused beside the plain `url_env`/`url_file` (`ShardsBesideUrl`), empty (`Empty`), longer than the 1024 slots (`TooLarge`), with a reference repeated (`Duplicate`), or, for several endpoints, beside `mode: sentinel` (`config validate` refuses it at `backend.redis.mode`, and opening the Backend refuses it too). Two entries that reach one keyspace are refused naming both, when the Backend is opened: the same host (without regard to case) and port and the same database number, however the URLs differ in credentials, scheme, a default port or database spelled out, or options. Two databases of one server are two keyspaces and so two shards. This check needs the resolved URLs, which `config validate` does not read, so only the repeated reference is caught there. A config with one endpoint, however written, renders back as the plain key and opens the plain adapter. The shard options (pool size, timeouts, TLS, `key_prefix`) are shared by all shards. A secret reference is named `backend.redis.shards[i].url`.

## Consequences

The order of the list is data: reordering it on a Backend that holds data would move slots between shards, and this version does not move data. Per-shard options and sentinel per shard are not offered.
