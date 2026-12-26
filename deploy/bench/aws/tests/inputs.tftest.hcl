# What a variable lets through and what it refuses, and what a variable changes, against mocked providers.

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

run "a_zone_given_by_name_is_refused" {
  command = plan
  variables {
    availability_zone_id = "us-east-1a"
  }
  expect_failures = [var.availability_zone_id]
}

run "a_zone_id_of_another_region_shape_is_accepted" {
  command = plan
  variables {
    availability_zone_id = "use1-az4"
  }
  assert {
    condition     = aws_subnet.private.availability_zone_id == "use1-az4"
    error_message = "the zone ID of the variable reaches the subnet"
  }
}

run "an_unpinned_image_tag_is_refused" {
  command = plan
  variables {
    ostrel_image_tag = "latest"
  }
  expect_failures = [var.ostrel_image_tag]
}

run "a_tag_that_is_not_three_numbers_is_refused" {
  command = plan
  variables {
    ostrel_image_tag = "0.1"
  }
  expect_failures = [var.ostrel_image_tag]
}

run "a_tag_with_a_v_is_refused" {
  command = plan
  variables {
    ostrel_image_tag = "v0.1.0"
  }
  expect_failures = [var.ostrel_image_tag]
}

run "an_empty_tag_is_refused" {
  command = plan
  variables {
    ostrel_image_tag = ""
  }
  expect_failures = [var.ostrel_image_tag]
}

run "a_released_tag_reaches_both_task_definitions" {
  command = plan
  variables {
    ostrel_image_tag = "0.2.3"
  }
  assert {
    condition     = one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.image if c.name == "ostrel"]) == "ghcr.io/naharoo/ostrel:0.2.3" && one([for c in jsondecode(aws_ecs_task_definition.migrate.container_definitions) : c.image if c.name == "ostrel"]) == "ghcr.io/naharoo/ostrel:0.2.3"
    error_message = "the node and the migrate task run the tag that was given"
  }
}

run "arm64_chooses_the_graviton_host_its_ami_and_the_task_architecture" {
  command = apply
  variables {
    node_arch = "arm64"
  }
  override_data {
    target = data.aws_ssm_parameter.node_ami
    values = {
      value = "ami-node-arm"
    }
  }
  assert {
    condition     = data.aws_ssm_parameter.node_ami.name == "/aws/service/ecs/optimized-ami/amazon-linux-2023/arm64/recommended/image_id"
    error_message = "the arm64 AMI is read from the arm64 ECS-optimised parameter"
  }
  assert {
    condition     = length(aws_instance.node_host) == 3 && alltrue([for h in aws_instance.node_host : h.instance_type == "c7g.large" && h.ami == "ami-node-arm"])
    error_message = "three c7g.large hosts on the arm64 AMI"
  }
  assert {
    condition     = one(aws_ecs_task_definition.node.runtime_platform).cpu_architecture == "ARM64" && one(aws_ecs_task_definition.migrate.runtime_platform).cpu_architecture == "ARM64"
    error_message = "both task definitions run on ARM64"
  }
  assert {
    condition     = aws_instance.bench_host.instance_type == "c7i.4xlarge" && data.aws_ssm_parameter.bench_host_ami.name == "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64"
    error_message = "the bench host stays x86_64 whichever architecture the nodes run"
  }
}

run "an_unknown_architecture_is_refused" {
  command = plan
  variables {
    node_arch = "riscv64"
  }
  expect_failures = [var.node_arch]
}

run "a_cache_type_that_is_not_one_is_refused" {
  command = plan
  variables {
    node_type = "m7g.large"
  }
  expect_failures = [var.node_type]
}

run "the_comparison_cache_type_is_accepted" {
  command = plan
  variables {
    node_type = "cache.m7g.large"
  }
  assert {
    condition     = aws_elasticache_replication_group.bench[0].node_type == "cache.m7g.large"
    error_message = "the cache type reaches the cache"
  }
}

run "a_replica_adds_a_node_and_failover" {
  command = plan
  variables {
    replica_count = 1
  }
  assert {
    condition     = aws_elasticache_replication_group.bench[0].num_cache_clusters == 2 && aws_elasticache_replication_group.bench[0].automatic_failover_enabled && aws_elasticache_replication_group.bench[0].multi_az_enabled
    error_message = "one replica means two cache nodes with failover"
  }
}

run "a_negative_replica_count_is_refused" {
  command = plan
  variables {
    replica_count = -1
  }
  expect_failures = [var.replica_count]
}

run "an_empty_key_prefix_is_refused_because_it_would_unlink_everything" {
  command = plan
  variables {
    key_prefix = ""
  }
  expect_failures = [var.key_prefix]
}

run "a_key_prefix_without_a_colon_is_refused" {
  command = plan
  variables {
    key_prefix = "ostrel"
  }
  expect_failures = [var.key_prefix]
}

run "a_key_prefix_with_a_glob_character_is_refused" {
  command = plan
  variables {
    key_prefix = "ost*rel:"
  }
  expect_failures = [var.key_prefix]
}

run "a_key_prefix_inside_the_harnesss_own_is_refused" {
  command = plan
  variables {
    key_prefix = "bench-nodes:"
  }
  expect_failures = [var.key_prefix]
}

run "another_key_prefix_reaches_the_node_the_user_and_the_reset" {
  command = apply
  variables {
    key_prefix = "other:"
  }
  assert {
    condition     = aws_elasticache_user.node[0].access_string == "on ~other:* resetchannels &other:* -@all +@read +@write +@scripting +@pubsub +@connection -@dangerous +info +time +config|get" && aws_elasticache_user.bench_admin[0].access_string == "on ~other:* ~bench-* -@all +@connection -@dangerous +info +scan +unlink"
    error_message = "the prefix reaches the users' rules"
  }
  assert {
    condition     = yamldecode(output.node_config).backend.redis.key_prefix == "other:" && strcontains(aws_instance.bench_host.user_data, "BENCH_UNLINK_PREFIXES=\"other: bench-\"")
    error_message = "the prefix reaches the node's config and the reset"
  }
}

run "a_role_that_is_not_a_role_arn_is_refused" {
  command = plan
  variables {
    agent_trusted_role_arn = "not-an-arn"
  }
  expect_failures = [var.agent_trusted_role_arn]
}

run "a_wildcard_trust_is_refused" {
  command = plan
  variables {
    agent_trusted_role_arn = "*"
  }
  expect_failures = [var.agent_trusted_role_arn]
}

run "an_account_root_as_trust_is_refused" {
  command = plan
  variables {
    agent_trusted_role_arn = "arn:aws:iam::123456789012:root"
  }
  expect_failures = [var.agent_trusted_role_arn]
}

run "a_connection_limit_below_the_held_connections_is_refused" {
  command = plan
  variables {
    max_connections = 20000
  }
  expect_failures = [var.max_connections]
}

run "a_db_class_that_is_not_one_is_refused" {
  command = plan
  variables {
    valkey_enabled    = false
    rds_enabled       = true
    db_instance_class = "m7g.large"
  }
  expect_failures = [var.db_instance_class]
}

run "the_comparison_db_class_is_accepted" {
  command = plan
  variables {
    valkey_enabled    = false
    rds_enabled       = true
    db_instance_class = "db.m7g.large"
  }
  assert {
    condition     = aws_db_instance.bench[0].instance_class == "db.m7g.large"
    error_message = "the class reaches the database"
  }
}

run "an_engine_that_is_not_the_newest_major_is_refused" {
  command = plan
  variables {
    valkey_enabled          = false
    rds_enabled             = true
    postgres_engine_version = "16.4"
  }
  expect_failures = [var.postgres_engine_version]
}

run "a_standby_zone_given_by_name_is_refused" {
  command = plan
  variables {
    valkey_enabled                  = false
    rds_enabled                     = true
    rds_second_availability_zone_id = "us-east-1b"
  }
  expect_failures = [var.rds_second_availability_zone_id]
}

run "a_standby_zone_equal_to_the_hot_path_zone_is_refused" {
  command = plan
  variables {
    valkey_enabled                  = false
    rds_enabled                     = true
    rds_second_availability_zone_id = "use1-az1"
  }
  expect_failures = [aws_subnet.rds_standby]
}

run "both_backends_at_once_are_refused" {
  command = plan
  variables {
    valkey_enabled = true
    rds_enabled    = true
  }
  expect_failures = [aws_ecs_task_definition.node]
}

run "a_plan_without_a_backend_is_refused" {
  command = plan
  variables {
    valkey_enabled = false
    rds_enabled    = false
  }
  expect_failures = [aws_ecs_task_definition.node]
}
