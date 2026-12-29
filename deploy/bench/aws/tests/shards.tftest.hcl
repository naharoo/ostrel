# The shard count of the bench environment's cache, shown against mocked providers: nothing here reaches an account.

mock_provider "aws" {
  mock_resource "aws_iam_role" {
    defaults = {
      arn = "arn:aws:iam::123456789012:role/mock"
    }
  }
  mock_resource "aws_service_discovery_service" {
    defaults = {
      arn = "arn:aws:servicediscovery:us-east-1:123456789012:service/mock"
    }
  }
  mock_data "aws_iam_policy" {
    defaults = {
      arn = "arn:aws:iam::aws:policy/mock"
    }
  }
}
mock_provider "random" {}

override_resource {
  target = aws_security_group.bench_host
  values = {
    id = "sg-bench-host"
  }
}

override_resource {
  target = aws_security_group.node_host
  values = {
    id = "sg-node-host"
  }
}

override_resource {
  target = aws_security_group.node
  values = {
    id = "sg-node"
  }
}

override_resource {
  target = aws_security_group.valkey[0]
  values = {
    id = "sg-valkey"
  }
}

override_resource {
  target = aws_security_group.endpoints
  values = {
    id = "sg-endpoints"
  }
}

override_resource {
  target = aws_subnet.private
  values = {
    id = "subnet-private"
  }
}

override_resource {
  target = aws_subnet.public
  values = {
    id = "subnet-public"
  }
}

override_resource {
  target = aws_secretsmanager_secret.bench["node_backend_url"]
  values = {
    id  = "secret-node-backend-url"
    arn = "arn:aws:secretsmanager:us-east-1:123456789012:secret:node-backend-url"
  }
}

override_resource {
  target = aws_secretsmanager_secret.bench["signing_keys"]
  values = {
    id  = "secret-signing-keys"
    arn = "arn:aws:secretsmanager:us-east-1:123456789012:secret:signing-keys"
  }
}

override_resource {
  target = aws_secretsmanager_secret.bench["bench_admin_url"]
  values = {
    id  = "secret-bench-admin-url"
    arn = "arn:aws:secretsmanager:us-east-1:123456789012:secret:bench-admin-url"
  }
}

override_resource {
  target = aws_secretsmanager_secret.bench["bench_runner_url"]
  values = {
    id  = "secret-bench-runner-url"
    arn = "arn:aws:secretsmanager:us-east-1:123456789012:secret:bench-runner-url"
  }
}

override_resource {
  target = aws_secretsmanager_secret.bench["client_secret"]
  values = {
    id  = "secret-client-secret"
    arn = "arn:aws:secretsmanager:us-east-1:123456789012:secret:client-secret"
  }
}

override_resource {
  target = aws_secretsmanager_secret.bench["admin_client_secret"]
  values = {
    id  = "secret-admin-client-secret"
    arn = "arn:aws:secretsmanager:us-east-1:123456789012:secret:admin-client-secret"
  }
}

override_data {
  target = data.aws_ssm_parameter.node_ami
  values = {
    value = "ami-node-x86"
  }
}

override_data {
  target = data.aws_ssm_parameter.bench_host_ami
  values = {
    value = "ami-bench-host"
  }
}

override_data {
  target = data.aws_availability_zone.hot_path
  values = {
    name = "mock-zone-a"
  }
}

variables {
  valkey_enabled           = true
  agent_trusted_role_arn   = "arn:aws:iam::123456789012:role/example-maintainer"
  signing_keys             = "{\"keys\":[{\"kid\":\"example\"}]}"
  client_secret            = "example-client-secret"
  client_secret_hash       = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA"
  admin_client_secret      = "example-admin-secret"
  admin_client_secret_hash = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdDI$aGFzaDI"
}

run "one_shard_is_the_cache_of_the_baseline_with_one_url_in_the_node_config" {
  command = plan

  assert {
    condition     = length(aws_elasticache_replication_group.shard) == 0 && var.valkey_shards == 1
    error_message = "one shard builds no cache beside the first"
  }
  assert {
    condition     = yamldecode(output.node_config).backend.redis.url_env == "OSTREL_REDIS_URL" && !contains(keys(yamldecode(output.node_config).backend.redis), "shards")
    error_message = "one shard names one URL and no list"
  }
  assert {
    condition     = toset(keys(aws_secretsmanager_secret.bench)) == toset(["node_backend_url", "signing_keys", "bench_admin_url", "bench_runner_url", "client_secret", "admin_client_secret"])
    error_message = "one shard adds no secret"
  }
  assert {
    condition     = !contains(keys(output.bench_host_environment), "BENCH_ADMIN_SHARD_URL_SECRETS")
    error_message = "one shard gives the reset no secret beyond the first's"
  }
}

run "four_shards_are_four_caches_of_one_size_that_the_nodes_list_in_order" {
  command = plan
  variables {
    valkey_shards = 4
    node_type     = "cache.m7g.large"
    replica_count = 1
  }

  assert {
    condition     = toset(keys(aws_elasticache_replication_group.shard)) == toset(["1", "2", "3"])
    error_message = "four shards are the first and three more"
  }
  assert {
    condition     = alltrue([for key, group in aws_elasticache_replication_group.shard : group.replication_group_id == "ostrel-bench-${key}" && group.node_type == "cache.m7g.large" && group.engine == "valkey" && group.num_cache_clusters == 2 && group.transit_encryption_enabled && group.at_rest_encryption_enabled && group.cluster_mode == "disabled"])
    error_message = "each shard is a cache of the first's type, replication and encryption"
  }
  assert {
    condition     = alltrue([for key, group in aws_elasticache_replication_group.shard : toset(group.security_group_ids) == toset([aws_security_group.valkey[0].id]) && toset(group.user_group_ids) == toset([aws_elasticache_user_group.bench[0].user_group_id]) && group.subnet_group_name == aws_elasticache_subnet_group.bench[0].name && group.parameter_group_name == aws_elasticache_parameter_group.bench[0].name])
    error_message = "each shard shares the first's security group, users, subnets and parameters"
  }
  assert {
    condition     = aws_elasticache_replication_group.bench[0].replication_group_id == "ostrel-bench"
    error_message = "the first shard keeps its address"
  }
  assert {
    condition     = yamldecode(output.node_config).backend.redis.shards == [{ url_env = "OSTREL_REDIS_URL" }, { url_env = "OSTREL_REDIS_URL_1" }, { url_env = "OSTREL_REDIS_URL_2" }, { url_env = "OSTREL_REDIS_URL_3" }]
    error_message = "the nodes list the shards in order, the first by its own variable"
  }
  assert {
    condition     = !contains(keys(yamldecode(output.node_config).backend.redis), "url_env")
    error_message = "a list of shards beside one URL is a config the node refuses"
  }
}

run "each_shard_after_the_first_has_a_secret_of_its_own_that_the_node_task_and_its_role_read" {
  command = plan
  variables {
    valkey_shards = 3
  }

  assert {
    condition     = toset(keys(aws_secretsmanager_secret.bench)) == toset(["node_backend_url", "signing_keys", "bench_admin_url", "bench_runner_url", "client_secret", "admin_client_secret", "node_shard_url_1", "node_shard_url_2", "bench_admin_shard_url_1", "bench_admin_shard_url_2"])
    error_message = "a node URL secret and a bench-admin URL secret per shard after the first"
  }
  assert {
    condition     = { for s in one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.secrets if c.name == "ostrel"]) : s.name => s.valueFrom } == { OSTREL_REDIS_URL = aws_secretsmanager_secret.bench["node_backend_url"].arn, OSTREL_SIGNING_KEYS = aws_secretsmanager_secret.bench["signing_keys"].arn, OSTREL_REDIS_URL_1 = aws_secretsmanager_secret.bench["node_shard_url_1"].arn, OSTREL_REDIS_URL_2 = aws_secretsmanager_secret.bench["node_shard_url_2"].arn }
    error_message = "the task fills one variable per shard from its secret"
  }
  assert {
    condition     = toset(one([for s in jsondecode(aws_iam_role_policy.execution.policy).Statement : s.Resource if contains(flatten([s.Action]), "secretsmanager:GetSecretValue")])) == toset([for k in ["node_backend_url", "signing_keys", "node_shard_url_1", "node_shard_url_2"] : aws_secretsmanager_secret.bench[k].arn])
    error_message = "the execution role reads the secrets of every shard and no other"
  }
  assert {
    condition     = toset(one([for s in jsondecode(aws_iam_role_policy.bench_host.policy).Statement : s.Resource if contains(flatten([s.Action]), "secretsmanager:GetSecretValue")])) == toset([for k in ["bench_admin_url", "bench_runner_url", "client_secret", "admin_client_secret", "bench_admin_shard_url_1", "bench_admin_shard_url_2"] : aws_secretsmanager_secret.bench[k].arn])
    error_message = "the bench host reads the bench-admin URL of every shard and no shard's node URL"
  }
  assert {
    condition     = output.bench_host_environment.BENCH_ADMIN_SHARD_URL_SECRETS == "ostrel-bench/bench_admin_shard_url_1 ostrel-bench/bench_admin_shard_url_2"
    error_message = "the reset is told the bench-admin URL secret of each shard after the first, in order"
  }
}

run "a_shard_count_that_is_not_a_whole_number_from_one_to_sixteen_is_refused" {
  command = plan
  variables {
    valkey_shards = 0
  }
  expect_failures = [var.valkey_shards]
}

run "seventeen_shards_are_refused" {
  command = plan
  variables {
    valkey_shards = 17
  }
  expect_failures = [var.valkey_shards]
}

run "a_fraction_of_a_shard_is_refused" {
  command = plan
  variables {
    valkey_shards = 1.5
  }
  expect_failures = [var.valkey_shards]
}

run "shards_beside_the_database_are_refused" {
  command = plan
  variables {
    valkey_enabled = false
    rds_enabled    = true
    valkey_shards  = 2
  }
  expect_failures = [aws_ecs_task_definition.node]
}
