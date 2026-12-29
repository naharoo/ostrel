# The Backend: ElastiCache for Valkey, cluster mode disabled, one primary in the hot-path zone, TLS in transit and
# RBAC with the mandatory default user switched off.
#
# Every resource here gained a count when RDS became an alternative, and each carries a moved block: on a cell that
# keeps the cache (valkey_enabled = true) a state applied before that plans a move to the counted address, never a
# destroy-and-create of a live cache. Switching the cell to RDS destroys the cache, as it must.

moved {
  from = aws_elasticache_subnet_group.bench
  to   = aws_elasticache_subnet_group.bench[0]
}

moved {
  from = aws_elasticache_parameter_group.bench
  to   = aws_elasticache_parameter_group.bench[0]
}

moved {
  from = aws_elasticache_user.default
  to   = aws_elasticache_user.default[0]
}

moved {
  from = aws_elasticache_user.node
  to   = aws_elasticache_user.node[0]
}

moved {
  from = aws_elasticache_user.bench_admin
  to   = aws_elasticache_user.bench_admin[0]
}

moved {
  from = aws_elasticache_user.bench_runner
  to   = aws_elasticache_user.bench_runner[0]
}

moved {
  from = aws_elasticache_user_group.bench
  to   = aws_elasticache_user_group.bench[0]
}

moved {
  from = aws_elasticache_replication_group.bench
  to   = aws_elasticache_replication_group.bench[0]
}

resource "aws_elasticache_subnet_group" "bench" {
  count = var.valkey_enabled ? 1 : 0

  name       = "ostrel-bench"
  subnet_ids = [aws_subnet.private.id]

  tags = local.tags
}

# ElastiCache refuses CONFIG, so a node cannot read the policy and only warns; the default policy is volatile-lru.
resource "aws_elasticache_parameter_group" "bench" {
  count = var.valkey_enabled ? 1 : 0

  name   = "ostrel-bench"
  family = "valkey8"

  parameter {
    name  = "maxmemory-policy"
    value = "noeviction"
  }

  tags = local.tags
}

# Passwords are letters and digits so that they sit in a URL as they are.
resource "random_password" "user" {
  for_each = var.valkey_enabled ? toset(["default", "node", "bench_admin", "bench_runner"]) : toset([])

  length  = 40
  special = false
}

# Every access string is written in the canonical form the ElastiCache API stores (`resetchannels` before the channel
# patterns, `-@all` before the grants, both implicit anyway): a string in any other spelling makes every apply rewrite
# the user back, a minutes-long modification per user each time.
locals {
  node_rule = "on ~${var.key_prefix}* resetchannels &${var.key_prefix}* -@all +@read +@write +@scripting +@pubsub +@connection -@dangerous +info +time +config|get"
  # The reset's user: INFO, SCAN and UNLINK, under the nodes' prefix and the harness's, and no other key. It may
  # connect, which clients do with AUTH, HELLO and CLIENT SETNAME, but not with the dangerous commands that CLIENT KILL
  # and CLIENT PAUSE belong to; INFO is one of those, so it is granted after them.
  admin_rule = "on ~${var.key_prefix}* ~${local.harness_key_prefix}* -@all +@connection -@dangerous +info +scan +unlink"
  # The harness's user: the nodes' rule over the harness's own prefix, for the in-process benchmarks and the INFO
  # readings around each row. It cannot touch a key of the nodes, and it cannot empty or interrupt the script cache
  # and the functions the nodes share (SCRIPT FLUSH, SCRIPT KILL and every FUNCTION command), which +@scripting grants.
  runner_rule = "on ~${local.harness_key_prefix}* resetchannels &${local.harness_key_prefix}* -@all +@read +@write +@scripting +@pubsub +@connection -@dangerous -script|flush -script|kill -function +info +time +config|get"
}

resource "aws_elasticache_user" "default" {
  count = var.valkey_enabled ? 1 : 0

  user_id       = "ostrel-bench-default"
  user_name     = "default"
  access_string = "off ~keys* -@all +get"
  engine        = "valkey"

  # Valkey refuses no-password-required. The user is off, so this password opens nothing and nobody is told it.
  authentication_mode {
    type      = "password"
    passwords = [random_password.user["default"].result]
  }

  tags = local.tags
}

resource "aws_elasticache_user" "node" {
  count = var.valkey_enabled ? 1 : 0

  user_id       = "ostrel-bench-node"
  user_name     = "ostrel-node"
  access_string = local.node_rule
  engine        = "valkey"

  authentication_mode {
    type      = "password"
    passwords = [random_password.user["node"].result]
  }

  tags = local.tags
}

resource "aws_elasticache_user" "bench_admin" {
  count = var.valkey_enabled ? 1 : 0

  user_id       = "ostrel-bench-admin"
  user_name     = "bench-admin"
  access_string = local.admin_rule
  engine        = "valkey"

  authentication_mode {
    type      = "password"
    passwords = [random_password.user["bench_admin"].result]
  }

  tags = local.tags
}

resource "aws_elasticache_user" "bench_runner" {
  count = var.valkey_enabled ? 1 : 0

  user_id       = "ostrel-bench-runner"
  user_name     = "bench-runner"
  access_string = local.runner_rule
  engine        = "valkey"

  authentication_mode {
    type      = "password"
    passwords = [random_password.user["bench_runner"].result]
  }

  tags = local.tags
}

resource "aws_elasticache_user_group" "bench" {
  count = var.valkey_enabled ? 1 : 0

  user_group_id = "ostrel-bench"
  engine        = "valkey"
  user_ids = [
    aws_elasticache_user.default[0].user_id,
    aws_elasticache_user.node[0].user_id,
    aws_elasticache_user.bench_admin[0].user_id,
    aws_elasticache_user.bench_runner[0].user_id,
  ]

  tags = local.tags
}

resource "aws_elasticache_replication_group" "bench" {
  count = var.valkey_enabled ? 1 : 0

  replication_group_id = "ostrel-bench"
  description          = "The Backend of the ostrel bench environment"

  engine               = "valkey"
  engine_version       = var.valkey_engine_version
  node_type            = var.node_type
  port                 = 6379
  parameter_group_name = aws_elasticache_parameter_group.bench[0].name

  cluster_mode       = "disabled"
  num_cache_clusters = 1 + var.replica_count
  # The nodes' zone, by the name its ID resolves to.
  preferred_cache_cluster_azs = [for _ in range(1 + var.replica_count) : data.aws_availability_zone.hot_path.name]
  automatic_failover_enabled  = var.replica_count > 0
  multi_az_enabled            = var.replica_count > 0

  subnet_group_name  = aws_elasticache_subnet_group.bench[0].name
  security_group_ids = [aws_security_group.valkey[0].id]

  transit_encryption_enabled = true
  transit_encryption_mode    = "required"
  at_rest_encryption_enabled = true
  user_group_ids             = [aws_elasticache_user_group.bench[0].user_group_id]

  snapshot_retention_limit = 0
  apply_immediately        = true

  tags = local.tags
}

# The shards after the first: one replication group each, of the first's type, version, parameters and users, in the
# same zone and behind the same security group. The first keeps its address, so that a state applied with one shard
# plans nothing but the additions when the count rises.
resource "aws_elasticache_replication_group" "shard" {
  for_each = toset(local.shard_positions)

  replication_group_id = "ostrel-bench-${each.key}"
  description          = "Shard ${each.key} of the Backend of the ostrel bench environment"

  engine               = "valkey"
  engine_version       = var.valkey_engine_version
  node_type            = var.node_type
  port                 = 6379
  parameter_group_name = aws_elasticache_parameter_group.bench[0].name

  cluster_mode                = "disabled"
  num_cache_clusters          = 1 + var.replica_count
  preferred_cache_cluster_azs = [for _ in range(1 + var.replica_count) : data.aws_availability_zone.hot_path.name]
  automatic_failover_enabled  = var.replica_count > 0
  multi_az_enabled            = var.replica_count > 0

  subnet_group_name  = aws_elasticache_subnet_group.bench[0].name
  security_group_ids = [aws_security_group.valkey[0].id]

  transit_encryption_enabled = true
  transit_encryption_mode    = "required"
  at_rest_encryption_enabled = true
  user_group_ids             = [aws_elasticache_user_group.bench[0].user_group_id]

  snapshot_retention_limit = 0
  apply_immediately        = true

  tags = local.tags
}
