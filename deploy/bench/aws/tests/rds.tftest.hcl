# The invariants of the bench environment when its Backend is the optional RDS for PostgreSQL, against mocked
# providers: nothing here reaches an account.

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
  target = aws_security_group.postgres[0]
  values = {
    id = "sg-postgres"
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
  target = aws_subnet.rds_standby[0]
  values = {
    id = "subnet-rds-standby"
  }
}

override_resource {
  target = aws_db_instance.bench[0]
  values = {
    address = "mock-db.internal"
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
  valkey_enabled           = false
  rds_enabled              = true
  agent_trusted_role_arn   = "arn:aws:iam::123456789012:role/example-maintainer"
  signing_keys             = "{\"keys\":[{\"kid\":\"example\"}]}"
  client_secret            = "example-client-secret"
  client_secret_hash       = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA"
  admin_client_secret      = "example-admin-secret"
  admin_client_secret_hash = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdDI$aGFzaDI"
}

run "the_database_is_the_newest_major_single_az_gp3_private_and_in_the_hot_path_zone" {
  command = apply

  assert {
    condition     = aws_db_instance.bench[0].engine == "postgres" && startswith(aws_db_instance.bench[0].engine_version, "18")
    error_message = "PostgreSQL 18, the newest major"
  }
  assert {
    condition     = aws_db_instance.bench[0].instance_class == "db.t4g.medium" && var.db_instance_class == "db.t4g.medium"
    error_message = "the class defaults to the first cell the milestone names"
  }
  assert {
    condition     = !aws_db_instance.bench[0].multi_az && aws_db_instance.bench[0].availability_zone == "mock-zone-a"
    error_message = "single-AZ, in the zone the hot path's ID resolves to"
  }
  assert {
    condition     = !aws_db_instance.bench[0].publicly_accessible
    error_message = "no public access"
  }
  assert {
    condition     = aws_db_instance.bench[0].storage_type == "gp3" && aws_db_instance.bench[0].storage_encrypted && aws_db_instance.bench[0].allocated_storage == 50
    error_message = "gp3, encrypted, 50 GB"
  }
  assert {
    condition     = aws_db_instance.bench[0].port == 5432 && aws_db_instance.bench[0].identifier == "ostrel-bench" && aws_db_instance.bench[0].db_name == "ostrel"
    error_message = "ostrel-bench serves the database ostrel on 5432"
  }
  assert {
    condition     = aws_db_instance.bench[0].backup_retention_period == 0 && aws_db_instance.bench[0].skip_final_snapshot && aws_db_instance.bench[0].apply_immediately
    error_message = "a short-lived environment: no backups, no final snapshot, changes applied at once"
  }
}

run "tls_is_forced_and_the_parameter_group_keeps_the_durable_defaults_with_pg_stat_statements" {
  command = apply

  assert {
    condition     = one([for p in aws_db_parameter_group.bench[0].parameter : p.value if p.name == "rds.force_ssl"]) == "1"
    error_message = "the server refuses a plaintext connection: rds.force_ssl is 1"
  }
  assert {
    condition     = one([for p in aws_db_parameter_group.bench[0].parameter : p if p.name == "shared_preload_libraries"]).value == "pg_stat_statements" && one([for p in aws_db_parameter_group.bench[0].parameter : p if p.name == "shared_preload_libraries"]).apply_method == "pending-reboot"
    error_message = "pg_stat_statements is preloaded; a static parameter applies at the first boot"
  }
  assert {
    condition     = toset([for p in aws_db_parameter_group.bench[0].parameter : p.name]) == toset(["rds.force_ssl", "shared_preload_libraries"])
    error_message = "the parameter group holds exactly rds.force_ssl and shared_preload_libraries: the durable defaults stay because no third parameter exists to loosen them"
  }
  assert {
    condition     = startswith(aws_db_parameter_group.bench[0].family, "postgres18")
    error_message = "the family is the engine's major"
  }
  assert {
    condition     = aws_db_instance.bench[0].parameter_group_name == aws_db_parameter_group.bench[0].name
    error_message = "the database uses that parameter group"
  }
}

run "the_database_is_reached_only_from_the_hot_path_groups_on_5432" {
  command = apply

  assert {
    condition     = toset([for r in values(aws_vpc_security_group_ingress_rule.allowed) : r.referenced_security_group_id if r.security_group_id == aws_security_group.postgres[0].id]) == toset([aws_security_group.node.id, aws_security_group.bench_host.id])
    error_message = "the database must accept the nodes' group and the bench host's group and no other source"
  }
  assert {
    condition     = alltrue([for r in values(aws_vpc_security_group_ingress_rule.allowed) : r.from_port == 5432 && r.to_port == 5432 && r.ip_protocol == "tcp" if r.security_group_id == aws_security_group.postgres[0].id])
    error_message = "the database must accept 5432 over tcp and nothing else"
  }
  assert {
    condition     = toset(aws_db_instance.bench[0].vpc_security_group_ids) == toset([aws_security_group.postgres[0].id])
    error_message = "the database must wear the database group alone"
  }
  assert {
    condition     = length([for key, rule in aws_vpc_security_group_ingress_rule.allowed : key if startswith(key, "valkey")]) == 0
    error_message = "a plan with the database opens no cache port"
  }
}

run "the_subnet_group_spans_a_second_zone_the_database_does_not_sit_in" {
  command = apply

  assert {
    condition     = toset(aws_db_subnet_group.bench[0].subnet_ids) == toset([aws_subnet.private.id, aws_subnet.rds_standby[0].id])
    error_message = "RDS refuses a subnet group of one zone, so a second subnet exists only to satisfy it"
  }
  assert {
    condition     = aws_subnet.rds_standby[0].availability_zone_id == "use1-az2" && var.rds_second_availability_zone_id == "use1-az2"
    error_message = "the standby subnet sits in the second zone named by its ID"
  }
  assert {
    condition     = aws_db_instance.bench[0].db_subnet_group_name == aws_db_subnet_group.bench[0].name
    error_message = "the database uses that subnet group"
  }
}

run "with_rds_on_there_is_no_cache" {
  command = apply

  assert {
    condition     = length(aws_elasticache_replication_group.bench) == 0 && length(aws_elasticache_subnet_group.bench) == 0 && length(aws_elasticache_parameter_group.bench) == 0 && length(aws_elasticache_user_group.bench) == 0 && length(aws_elasticache_user.default) == 0 && length(aws_elasticache_user.node) == 0 && length(aws_elasticache_user.bench_admin) == 0 && length(aws_elasticache_user.bench_runner) == 0 && length(aws_security_group.valkey) == 0
    error_message = "a plan with the database builds nothing of the cache"
  }
}

run "the_urls_hold_each_role_and_no_password_lands_in_an_output" {
  command = apply

  assert {
    condition     = startswith(aws_secretsmanager_secret_version.bench["node_backend_url"].secret_string, "postgres://ostrel_node:") && endswith(aws_secretsmanager_secret_version.bench["node_backend_url"].secret_string, "@mock-db.internal:5432/ostrel")
    error_message = "the nodes' URL is a postgres:// URL of the serving role, with no sslmode: the node's own tls setting forces TLS"
  }
  assert {
    condition     = startswith(aws_secretsmanager_secret_version.bench["bench_admin_url"].secret_string, "postgres://ostrel_admin:") && endswith(aws_secretsmanager_secret_version.bench["bench_admin_url"].secret_string, "?sslmode=require")
    error_message = "the reset's URL is the master role's, asking for TLS so libpq never falls back to plaintext"
  }
  assert {
    condition     = startswith(aws_secretsmanager_secret_version.bench["bench_runner_url"].secret_string, "postgres://bench_runner:") && endswith(aws_secretsmanager_secret_version.bench["bench_runner_url"].secret_string, "?sslmode=require")
    error_message = "the harness's URL is the runner role's, asking for TLS"
  }
  assert {
    condition     = toset(keys(aws_secretsmanager_secret.bench)) == toset(["node_backend_url", "signing_keys", "bench_admin_url", "bench_runner_url", "client_secret", "admin_client_secret"])
    error_message = "the same six secrets as on the cache"
  }
  assert {
    condition     = !strcontains(output.node_config, random_password.role["node"].result) && !strcontains(jsonencode(output.bench_host_environment), random_password.role["node"].result) && !strcontains(jsonencode(output.bench_host_environment), random_password.role["admin"].result) && !strcontains(jsonencode(output.bench_host_environment), random_password.role["runner"].result)
    error_message = "no database password reaches the config or the host's environment"
  }
}

run "the_deployed_config_is_postgres_and_holds_no_secret" {
  command = apply

  assert {
    condition     = yamldecode(output.node_config).backend.kind == "postgres" && yamldecode(output.node_config).backend.postgres.url_env == "OSTREL_POSTGRES_URL" && yamldecode(output.node_config).backend.postgres.schema == "ostrel"
    error_message = "the Backend is postgres, named by environment variable, in the schema the serving role owns"
  }
  assert {
    condition     = yamldecode(output.node_config).backend.postgres.tls.enabled && yamldecode(output.node_config).backend.postgres.tls.insecure_skip_verify
    error_message = "the node encrypts to the database and does not verify the server, whose CA is RDS's own and in no image"
  }
  assert {
    condition     = { for s in one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.secrets if c.name == "ostrel"]) : s.name => s.valueFrom } == { OSTREL_POSTGRES_URL = aws_secretsmanager_secret.bench["node_backend_url"].arn, OSTREL_SIGNING_KEYS = aws_secretsmanager_secret.bench["signing_keys"].arn }
    error_message = "the nodes' Backend URL arrives as OSTREL_POSTGRES_URL, and nothing else is a secret of the node"
  }
  assert {
    condition     = !strcontains(output.node_config, "postgres://") && !strcontains(output.node_config, var.client_secret) && !strcontains(output.node_config, var.admin_client_secret) && !strcontains(output.node_config, var.signing_keys)
    error_message = "the config holds none of the secrets"
  }
  assert {
    condition     = output.node_config == file("${path.module}/tests/fixtures/node-config-postgres.yaml")
    error_message = "the config tofu renders for these inputs is the fixture the gate gives to ostrel config check"
  }
}

run "the_reset_drops_the_schemas_the_environment_names" {
  command = apply

  assert {
    condition     = output.reset_command == "/usr/local/bin/bench-cluster reset"
    error_message = "the remote rig is given the same one command to reset with"
  }
  assert {
    condition     = { for line in split("\n", trimspace(one([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f.content if f.path == "/etc/ostrel-bench/bench.env"]))) : split("=", line)[0] => trimsuffix(trimprefix(join("=", slice(split("=", line), 1, length(split("=", line)))), "\""), "\"") } == { BENCH_REGION = "us-east-1", BENCH_CLUSTER = "ostrel-bench", BENCH_SERVICE = "ostrel-bench-nodes", BENCH_MIGRATE_FAMILY = "ostrel-bench-migrate", BENCH_SUBNET_ID = "subnet-private", BENCH_SECURITY_GROUP_ID = "sg-node", BENCH_NODE_DESIRED_COUNT = "3", BENCH_BACKEND = "postgres", BENCH_DROP_SCHEMA_PREFIXES = "ostrel bench_", BENCH_NODE_SCHEMA = "ostrel", BENCH_NODE_ROLE = "ostrel_node", BENCH_NODE_URL_SECRET = "ostrel-bench/node_backend_url", BENCH_ADMIN_URL_SECRET = "ostrel-bench/bench_admin_url", BENCH_RUNNER_URL_SECRET = "ostrel-bench/bench_runner_url", BENCH_CLIENT_SECRET_SECRET = "ostrel-bench/client_secret", BENCH_ADMIN_CLIENT_SECRET_SECRET = "ostrel-bench/admin_client_secret", BENCH_NODES_NAME = "nodes.ostrel-bench.internal", BENCH_HARNESS_SCHEMA_PREFIX = "bench_remote_", BENCH_HARNESS = "/home/ec2-user/ostrel/target/release/ostrel-bench" }
    error_message = "the host's environment is exactly the names the scripts read on Postgres, with no key prefix of Redis among them"
  }
  assert {
    condition     = !strcontains(file("${path.module}/scripts/bench-cluster.sh"), "TRUNCATE") && !strcontains(file("${path.module}/scripts/bench-cluster.sh"), "DROP DATABASE")
    error_message = "the reset never truncates and never drops the database: it drops the schemas under the prefixes"
  }
}

run "the_harness_schema_prefix_is_the_runners_to_create_and_the_resets_to_drop" {
  command = apply

  assert {
    condition = alltrue([for env in [{ for line in split("\n", trimspace(one([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f.content if f.path == "/etc/ostrel-bench/bench.env"]))) : split("=", line)[0] => trimsuffix(trimprefix(join("=", slice(split("=", line), 1, length(split("=", line)))), "\""), "\"") }] :
      startswith(env.BENCH_HARNESS_SCHEMA_PREFIX, "bench_") && endswith(env.BENCH_HARNESS_SCHEMA_PREFIX, "_")
      && anytrue([for dropped in split(" ", env.BENCH_DROP_SCHEMA_PREFIXES) : startswith(env.BENCH_HARNESS_SCHEMA_PREFIX, dropped)])
      && anytrue([for dropped in split(" ", env.BENCH_DROP_SCHEMA_PREFIXES) : startswith(env.BENCH_NODE_SCHEMA, dropped)])
      && !startswith(env.BENCH_HARNESS_SCHEMA_PREFIX, env.BENCH_NODE_SCHEMA)
      && !startswith(env.BENCH_NODE_SCHEMA, env.BENCH_HARNESS_SCHEMA_PREFIX)
    ])
    error_message = "the prefix the runbook gives the harness's in-process benchmarks begins with bench_, ends in the underscore the remote rig requires, is reclaimed by the schema drops of the reset, and is never the nodes' schema"
  }
}

run "the_host_bootstraps_the_roles_and_reads_the_nodes_url_for_it" {
  command = apply

  assert {
    condition     = toset(one([for s in jsondecode(aws_iam_role_policy.bench_host.policy).Statement : s.Resource if contains(flatten([s.Action]), "secretsmanager:GetSecretValue")])) == toset([for k in ["bench_admin_url", "bench_runner_url", "client_secret", "admin_client_secret", "node_backend_url"] : aws_secretsmanager_secret.bench[k].arn])
    error_message = "the host reads the harness's four secrets and, on Postgres alone, the nodes' URL: the bootstrap sets the serving role's password, and the master role it already reads may become the serving role anyway"
  }
  assert {
    condition     = strcontains(aws_instance.bench_host.user_data, "postgresql17") && strcontains(aws_instance.bench_host.user_data, "truststore.pki.rds.amazonaws.com/us-east-1/us-east-1-bundle.pem") && strcontains(aws_instance.bench_host.user_data, "update-ca-trust")
    error_message = "cloud-init installs psql for the reset and the bootstrap, and the region's RDS truststore so the harness verifies the server"
  }
  assert {
    condition     = length(yamldecode(aws_instance.bench_host.user_data).runcmd) == 1 && strcontains(yamldecode(aws_instance.bench_host.user_data).runcmd[0][2], "update-ca-trust")
    error_message = "the truststore install is a step of the host's one sh -e script, so a failed fetch fails cloud-init"
  }
}

run "every_rds_resource_that_takes_tags_is_tagged_with_the_project" {
  command = apply

  assert {
    condition     = alltrue([for t in [aws_db_instance.bench[0].tags, aws_db_subnet_group.bench[0].tags, aws_db_parameter_group.bench[0].tags, aws_subnet.rds_standby[0].tags, aws_security_group.postgres[0].tags] : t["Project"] == "ostrel-bench"])
    error_message = "every RDS resource carries Project=ostrel-bench"
  }
}
