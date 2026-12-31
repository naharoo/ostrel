# 1575. A shard of `backend.redis` sets what identifies and connects to it, and the protocol options stay the cluster's

- Status: Accepted. Amends [1523](1523-backend-redis-names-its-shards-by-a-list-of-endpoints-and-a-list-of-one-is-the-plain-key.md)
- Date: 2026-12-30

## Context

[1523](1523-backend-redis-names-its-shards-by-a-list-of-endpoints-and-a-list-of-one-is-the-plain-key.md) gave a shard a URL and nothing else: every option was the section's and `mode: sentinel` was refused beside several endpoints. A deployment of shards that follow Sentinel masters of their own, or shards that differ in TLS, pool size or credentials, could not be written.

## Decision

An entry of `backend.redis.shards` may set, besides its `url_env` / `url_file`, the options that identify and connect to that one server: `mode`, `sentinel` (master name, sentinel addresses and password), `tls` (with its client certificate) and `pool_size`. A section an entry sets replaces the section's whole, never key by key; an entry that sets none is read as the section's. Sentinel is therefore allowed beside several endpoints, each shard following a master of its own; shards that name the same master on sentinels that share a node (as shards that inherit one `sentinel` section do) reach one keyspace, since a sentinel belongs to one deployment, and are refused as the same server naming both, when the Backend is opened; the same master name on sentinels that share none is two deployments and two shards. Two spellings of one sentinel host are not told apart. A standalone shard cannot be written under an inherited `sentinel` section: the section stays standalone and each Sentinel shard sets its own `mode` and `sentinel`. A fault of a value the entries inherit is reported once under the section's key, a fault of a value an entry sets under that entry's.

The options that carry protocol semantics stay the section's, on every shard, and `config check` refuses one set on an entry by its key (`command_timeout`, `key_prefix`, `pubsub_connections`):

- `command_timeout`: the lease of a contract deletion and the bound of the readiness probe derive from one command timeout ([1516](1516-a-contract-deletion-closes-its-ops-to-admission-on-every-shard-before-it-looks-for-their-calls.md), [1524](1524-the-node-probes-the-shards-together-each-bounded-by-its-own-command-timeout.md)); shards that differed would give the router no bound it could state.
- `key_prefix`: the slot and key layout is one across the shards.
- `pubsub_connections`: the subscriptions are spread by the node, not by a shard.

A single entry that sets options stays a list in the rendering of the config; a single entry that sets none is the plain key, as before. A node warns, per shard, about a shard whose connection is not secured. Secret references an entry holds are named `backend.redis.shards[i].sentinel.password` and `backend.redis.shards[i].tls.client_cert.key`.

## Consequences

Mixed deployments (TLS on some servers, Sentinel on others, a larger pool for a hot shard) can be written. The order of the list is still the shard index. A new connection option is classified when it is added: it is per shard if it only says how to reach one server, and shared if the router derives a bound or a layout from it.

## Alternatives considered

- Every option per shard, `command_timeout` included: refused, as the deletion lease would take the largest timeout, or the router would have to pick one.
- A per-shard merge of sections key by key: refused as ambiguous for `tls` (is an absent `ca_file` the section's or none?).
