# 1541. The bench environment's cache is `valkey_shards` instances that the nodes list in order

- Status: Accepted
- Date: 2026-12-29

## Context

The AWS run measures the shard sweep at full size. The environment has one replication group for the cache, and the nodes read its URL from one secret.

## Decision

`valkey_shards` (a whole number from 1 to 16, default 1) is the count of cache instances. The first stays `aws_elasticache_replication_group.bench[0]` at its address, so a state applied before plans additions alone; each further one is a replication group `ostrel-bench-<position>` of the first's type, version, parameters, replicas, subnets, security group and users. The nodes' user is the same on every shard, and each further shard's URL is a secret of its own (`node_shard_url_<position>`) that the node task fills into `OSTREL_REDIS_URL_<position>`, and only the node's execution role reads. The rendered node config lists `backend.redis.shards` in order when the count is above 1 and keeps `url_env` otherwise. A count above 1 beside RDS is refused. The bench host's users reach the first shard alone.

## Consequences

Lowering the count destroys the instances above it and the data in them. The harness's readings of the Backend in a remote run are the first shard's; the load of every shard comes from CloudWatch. Written only: the maintainer applies it.
