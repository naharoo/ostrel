# Every secret is one entry of one resource, so that the recovery window is written once. A window of 0 lets a destroy
# followed by an apply succeed.

locals {
  backend_endpoint = aws_elasticache_replication_group.bench.primary_endpoint_address
  backend_url = {
    for user, name in { node = "ostrel-node", bench_admin = "bench-admin", bench_runner = "bench-runner" } :
    user => "rediss://${name}:${random_password.user[user].result}@${local.backend_endpoint}:6379"
  }

  secrets = {
    node_backend_url    = { value = local.backend_url["node"], purpose = "The nodes' Backend URL" }
    signing_keys        = { value = var.signing_keys, purpose = "The signing keys every node reads" }
    bench_admin_url     = { value = local.backend_url["bench_admin"], purpose = "The reset's Backend URL (bench-admin)" }
    bench_runner_url    = { value = local.backend_url["bench_runner"], purpose = "The harness's Backend URL (bench-runner)" }
    client_secret       = { value = var.client_secret, purpose = "The secret of the benchmarks' client" }
    admin_client_secret = { value = var.admin_client_secret, purpose = "The secret of the bench-admin client of the control port" }
  }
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
