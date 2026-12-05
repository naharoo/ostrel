# 0053. Redis adapter foundation

- Status: Accepted; amended by [0058](0058-redis-contracts-nodes-and-membership.md), [0065](0065-redis-tls.md)
- Date: 2026-12-03

## Context

[§21](../spec/21-backend-redis.md) specifies the Redis Backend: Redis OSS ≥ 7.0 or Valkey ≥ 7.2, standalone or Sentinel, one multiplexed command connection pool of `pool_size`, one pub/sub connection, RESP3, Lua scripts loaded with `SCRIPT LOAD` and run with `EVALSHA` (reloaded on `NOSCRIPT`), time from Redis `TIME` except under the `test-clock` feature, a refused start when `maxmemory-policy` is not `noeviction` (a warning when it cannot be read), and every key under `backend.redis.key_prefix`. [§6.4](../spec/06-deployment-runtime.md) step 4 has a starting node check the layout version that `ostrel migrate` writes ([Appendix D](../spec/d-redis-key-schema.md)). [§19.6](../spec/19-backend-abstraction.md) and [ADR 0050](0050-conformance-harness-and-fault-injection.md) make the conformance suite the adapter's contract. The spec names no Redis client crate, leaves the conformance keyspace isolation, the eviction-check edge cases and the meaning of the URL in Sentinel mode open, and says nothing about how the `test-clock` time argument reaches scripts beyond "an optional argument".

## Decision

**Client crate: `redis` (redis-rs) 1.8.3**, BSD-3-Clause, with `default-features = false` and the features `tokio-comp`, `script` and `sentinel`. Compared on 2026-12-03:

| | `redis` (redis-rs) | `fred` |
|---|---|---|
| Latest release | 1.8.3, 2026-11-23 | 10.1.0, 2025-02-27 (none since) |
| Licence | BSD-3-Clause | MIT |
| Sentinel | `sentinel` feature: `SentinelClient` resolves the primary per connection | `sentinel-client` feature |
| Scripts | `Script` computes the SHA1; `EVALSHA` and `SCRIPT LOAD` are plain commands | `i-scripts` commands |
| Connections | `MultiplexedConnection` (pipelined, cloneable); `ConnectionManager` reconnects to a fixed address | pools with reconnect policies |
| Pub/sub | async `PubSub`, RESP3 push messages | subscriber client |
| Runtime | tokio or smol | tokio (glommio, monoio optional) |

`fred` has the richer pool, but no release in 21 months and dependencies a release behind (`rand` 0.8, `socket2` 0.5); redis-rs is actively released and covers every need of [§21](../spec/21-backend-redis.md). Both licences are allowed.

**Command connections.** The adapter keeps its own pool of `pool_size` `MultiplexedConnection`s, used in turn, all opened at startup so an unreachable Redis fails the start. A command failing with an error redis-rs classes as needing a reconnect empties its slot; the slot's next use connects again. Behind Sentinel that reconnect asks the sentinels for the current primary, so the pool follows a failover. `ConnectionManager` is not used because it reconnects to the address it first resolved. Every connection speaks RESP3, which every supported server has. `backend.redis.command_timeout` is both the connect and the response timeout. The pub/sub connection (`pubsub_connections`) arrives with notifications.

**Execution classes of failures.** A refused connection, failing to get a connection, and the replies `READONLY`, `LOADING`, `MASTERDOWN` and `TRYAGAIN` prove the command did not run: `BackendError::NotExecuted`. Any other I/O failure after sending (timeout, dropped connection) is `Ambiguous`. An error reply (including `NOPERM`, a Lua error, a reply of the wrong type) is `Internal`: Redis does not roll back a failed script, so repeating it is not safe. The `RedisError` is the source in each case.

**Scripts.** A script's source is a time prelude followed by its body (`src/scripts/*.lua`); its SHA1 is computed over that source. All scripts are loaded at startup; `run` sends `EVALSHA` and, on `NOSCRIPT`, sends `SCRIPT LOAD` and the `EVALSHA` once more. This WP's scripts are `now` and `migrate`; every later transition adds its script the same way. Keys are always passed as `KEYS`.

**Time.** The prelude defines `backend_now()`: Redis `TIME` in microseconds. Under the `test-clock` cargo feature, `RedisBackend::connect_with_clock` uses a second prelude whose `backend_now()` is the script's last argument, which the adapter appends from the injected clock on every invocation. Without the feature neither the second prelude nor `connect_with_clock` exists, and the Redis prelude ignores extra arguments. `now()` runs the `now` script and never returns less than an earlier reading on the same node, as `TIME` can step back.

**Eviction check.** At startup `CONFIG GET maxmemory-policy`: `noeviction` passes; any other value, including a missing one, refuses the start (`ConnectError::EvictionPolicy`). A `NOPERM` reply (ACL without `config|get`) or an "unknown command" reply (`CONFIG` renamed or disabled, as managed services do) logs a WARN and starts. Any other failure, such as a timeout, refuses the start (`ConnectError::EvictionPolicyUnreadable`): it proves nothing about the policy.

**Layout version.** `LAYOUT_VERSION` is 1, stored as decimal text in `P meta:layout`. `migrate(to)` accepts only `to = 1` (otherwise `Invalid`); its script writes the layout only when none exists, so it is idempotent and atomic. A stored newer layout fails with `Conflict` (a migration never downgrades); a stored older layout without a migration path fails `Internal` (`NoMigrationPath`); a stored value that is not a positive decimal fails `Internal` (`LayoutUnreadable`), as does `layout_version` reading it. `check_layout(found)` is what a starting node applies: none or older → "run ostrel migrate", newer → "upgrade the node".

**Settings.** `RedisSettings::from_config` resolves `backend.redis.url` and the Sentinel password and parses once into a `RedisTarget` (a parsed `ConnectionInfo`, or a built `SentinelClient`), a `KeyPrefix` (non-empty, used verbatim), a non-zero pool size and a non-zero command timeout. In Sentinel mode the URL's host is ignored; its user, password and database apply to the primary. A mode without its section, or a section without its mode, is rejected. TLS (`tls.enabled`, `rediss://`, `valkeys://`) is rejected with `SettingsError::TlsNotSupported` until the M1 work package for Redis TLS adds it with `tls.ca_file` and `tls.insecure_skip_verify`, a choice of rustls crypto provider (`ring` or `aws-lc-rs`) and a TLS-enabled test server; failing loudly keeps a TLS config from silently connecting in plain text. Neither `Debug` output shows a password.

**Capabilities.** `native_expiry`, `notifications`, `durable` and `multi_node` are true; `max_value_bytes` is 512 MiB, Redis's string limit. They describe the finished adapter; methods not implemented yet fail with `RedisBackendError::NotImplemented`, which is `Internal` and never retried.

**Conformance isolation.** The suite runs on Redis 7.0 and Valkey 7.2, the oldest supported versions, from one integration test (`tests/conformance.rs`, modules `on_redis` and `on_valkey`) that requires the `test-clock` feature. nextest runs every test in its own process, so the factory starts a server per test and keeps it as long as the factory lives. Each Backend it creates also gets a unique key prefix (`conformance-<UUIDv7>:`), rather than a database number: notifications are pub/sub channels, which ignore the database number, a default server has only 16 databases, and a non-default prefix makes a key or channel that escapes the prefix visible. Tests that need Docker fail when it is unavailable, never skip.

**Dependencies.** `redis` 1.8.3 (BSD-3-Clause; every 1.x release requires `xxhash-rust`, licensed BSL-1.0, which `deny.toml` allows for that crate alone as a licence exception: the Boost licence is permissive and OSI-approved), `tracing` 0.1.44 (MIT, already in the graph) for the eviction warning, and `tokio` with `sync` for the pool's slot locks. For tests: `testcontainers` 0.28.0 (MIT OR Apache-2.0, default features off) to start servers, `tracing-subscriber` 0.3.23 (MIT, `fmt` only) to capture the warning, and the workspace's `uuid` for prefixes.

## Consequences

- `just test` and `just ready` need a reachable Docker daemon; inside a container that means mounting its socket ([`TESTING.md`](../TESTING.md)). GitHub-hosted Ubuntu runners have one.
- Redis Cluster stays out of scope ([ADR 0029](0029-redis-cluster-and-multi-region.md)); nothing here hash-tags keys.
- TLS, which [§21.1](../spec/21-backend-redis.md) lists as supported, follows in its own M1 work package; until then a TLS config fails at startup.
- The Redis run uses the named form `run_conformance!(factory; f1_…, …)` and lists exactly the catalogue entries the adapter implements; each Redis work package adds its entries, and the full form replaces the list once the whole suite is green on Redis.

## Alternatives considered

- **`fred`**: rejected for its release inactivity, see the table.
- **redis-rs `ConnectionManager`**: rejected; it does not follow a Sentinel failover.
- **A database number per conformance test**: rejected; it does not isolate notification channels and runs out at 16.
- **One shared server for all conformance tests**: rejected for now; nextest's process per test would need cross-process coordination (a setup script or reusable containers), and the unique prefix already makes sharing safe if that is added later.
- **Refusing to start when `CONFIG GET` is forbidden**: rejected; [§21.1](../spec/21-backend-redis.md) asks for a warning, since managed Redis commonly forbids it.
