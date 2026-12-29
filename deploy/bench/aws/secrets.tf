# Every secret is one entry of one resource, so that the recovery window is written once. A window of 0 lets a destroy
# followed by an apply succeed.

locals {
  valkey_endpoint = try(aws_elasticache_replication_group.bench[0].primary_endpoint_address, "")
  valkey_url = {
    for user, name in { node = "ostrel-node", bench_admin = "bench-admin", bench_runner = "bench-runner" } :
    user => "rediss://${name}:${try(random_password.user[user].result, "")}@${local.valkey_endpoint}:6379"
  }

  # The nodes' URL names no sslmode: their own tls setting forces TLS. The other two ask for it, so neither libpq nor
  # the harness ever falls back to plaintext (the server refuses plaintext anyway).
  rds_address = try(aws_db_instance.bench[0].address, "")
  postgres_url = {
    node         = "postgres://${local.node_role}:${try(random_password.role["node"].result, "")}@${local.rds_address}:5432/${local.rds_database}"
    bench_admin  = "postgres://${local.admin_role}:${try(random_password.role["admin"].result, "")}@${local.rds_address}:5432/${local.rds_database}?sslmode=require"
    bench_runner = "postgres://${local.runner_role}:${try(random_password.role["runner"].result, "")}@${local.rds_address}:5432/${local.rds_database}?sslmode=require"
  }

  backend_url = var.rds_enabled ? local.postgres_url : local.valkey_url

  # The shards after the first, by position: the nodes read each one's URL from a secret of its own, in the order of
  # backend.redis.shards, and the reset reads the bench-admin URL of each from another. The harness's user reaches the
  # first shard alone; the users are one group on every shard, so bench-admin has the same password on each.
  shard_positions = var.valkey_enabled ? [for position in range(1, var.valkey_shards) : tostring(position)] : []
  shard_secrets = merge(
    {
      for position in local.shard_positions :
      "node_shard_url_${position}" => {
        value   = "rediss://ostrel-node:${random_password.user["node"].result}@${aws_elasticache_replication_group.shard[position].primary_endpoint_address}:6379"
        purpose = "The nodes' Backend URL of shard ${position}"
      }
    },
    {
      for position in local.shard_positions :
      "bench_admin_shard_url_${position}" => {
        value   = "rediss://bench-admin:${random_password.user["bench_admin"].result}@${aws_elasticache_replication_group.shard[position].primary_endpoint_address}:6379"
        purpose = "The reset's Backend URL of shard ${position} (bench-admin)"
      }
    },
  )

  secrets = merge({
    node_backend_url    = { value = local.backend_url["node"], purpose = "The nodes' Backend URL" }
    signing_keys        = { value = var.signing_keys, purpose = "The signing keys every node reads" }
    bench_admin_url     = { value = local.backend_url["bench_admin"], purpose = "The reset's Backend URL (bench-admin)" }
    bench_runner_url    = { value = local.backend_url["bench_runner"], purpose = "The harness's Backend URL (bench-runner)" }
    client_secret       = { value = var.client_secret, purpose = "The secret of the benchmarks' client" }
    admin_client_secret = { value = var.admin_client_secret, purpose = "The secret of the bench-admin client of the control port" }
  }, local.shard_secrets)
}

resource "aws_secretsmanager_secret" "bench" {
  for_each = nonsensitive(toset(keys(local.secrets)))

  name                    = "ostrel-bench/${each.key}"
  description             = local.secrets[each.key].purpose
  recovery_window_in_days = 0

  tags = local.tags
}

resource "aws_secretsmanager_secret_version" "bench" {
  for_each = nonsensitive(toset(keys(local.secrets)))

  secret_id     = aws_secretsmanager_secret.bench[each.key].id
  secret_string = local.secrets[each.key].value
}
