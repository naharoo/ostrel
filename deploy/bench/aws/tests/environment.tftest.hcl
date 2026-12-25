# The invariants of the bench environment, shown against mocked providers: nothing here reaches an account.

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

run "the_hot_path_is_one_zone_chosen_by_its_id" {
  command = apply

  assert {
    condition     = data.aws_availability_zone.hot_path.zone_id == var.availability_zone_id && var.availability_zone_id == "use1-az1"
    error_message = "the zone must be looked up by the AZ ID of the variable, whose default is use1-az1"
  }
  assert {
    condition     = aws_subnet.private.availability_zone_id == var.availability_zone_id && aws_subnet.public.availability_zone_id == var.availability_zone_id
    error_message = "both subnets must sit in the zone named by its ID"
  }
  assert {
    condition     = !can(regex("availability_zone[ ]*=", file("${path.module}/network.tf")))
    error_message = "no subnet may name its zone by name: a name is not the same physical zone in every account"
  }
  assert {
    condition     = length(aws_elasticache_replication_group.bench[0].preferred_cache_cluster_azs) == 1 && aws_elasticache_replication_group.bench[0].preferred_cache_cluster_azs[0] == "mock-zone-a"
    error_message = "the cache must be placed in the zone the ID resolves to"
  }
  assert {
    condition     = aws_nat_gateway.bench.subnet_id == aws_subnet.public.id
    error_message = "the NAT gateway is in the public subnet"
  }
  assert {
    condition     = aws_vpc_endpoint.s3.vpc_endpoint_type == "Gateway" && toset([for e in aws_vpc_endpoint.interface : e.service_name]) == toset(["com.amazonaws.us-east-1.ssm", "com.amazonaws.us-east-1.ssmmessages", "com.amazonaws.us-east-1.ec2messages", "com.amazonaws.us-east-1.logs", "com.amazonaws.us-east-1.secretsmanager"])
    error_message = "a gateway endpoint for S3 and interface endpoints for the five control services, in us-east-1"
  }
  assert {
    condition     = alltrue([for e in aws_vpc_endpoint.interface : e.vpc_endpoint_type == "Interface" && e.private_dns_enabled && toset(e.subnet_ids) == toset([aws_subnet.private.id])])
    error_message = "the interface endpoints must be in the private subnet with private DNS"
  }
}

run "no_ingress_from_the_internet_and_none_on_port_22" {
  command = apply

  assert {
    condition     = alltrue([for r in values(aws_vpc_security_group_ingress_rule.allowed) : r.cidr_ipv4 == null && r.cidr_ipv6 == null && r.prefix_list_id == null && r.referenced_security_group_id != null])
    error_message = "every ingress rule must name a security group as its source: no CIDR block at all, 0.0.0.0/0 least of all"
  }
  assert {
    condition     = alltrue([for r in values(aws_vpc_security_group_ingress_rule.allowed) : !(r.from_port <= 22 && r.to_port >= 22)])
    error_message = "no ingress rule may open port 22"
  }
  assert {
    condition     = toset([for r in values(aws_vpc_security_group_ingress_rule.allowed) : r.security_group_id if r.security_group_id == aws_security_group.bench_host.id]) == toset([])
    error_message = "the bench host takes no ingress at all"
  }
  assert {
    condition     = toset([for r in values(aws_vpc_security_group_ingress_rule.allowed) : r.security_group_id if r.security_group_id == aws_security_group.node_host.id]) == toset([])
    error_message = "the hosts of the nodes take no ingress at all"
  }
}

run "the_nodes_are_reached_by_the_bench_host_on_four_ports_and_by_nobody_else" {
  command = apply

  assert {
    condition     = toset([for r in values(aws_vpc_security_group_ingress_rule.allowed) : r.from_port if r.security_group_id == aws_security_group.node.id]) == toset([7700, 7710, 7790, 9090])
    error_message = "the nodes must accept exactly 7700, 7710, 7790 and 9090"
  }
  assert {
    condition     = alltrue([for r in values(aws_vpc_security_group_ingress_rule.allowed) : r.referenced_security_group_id == aws_security_group.bench_host.id && r.from_port == r.to_port && r.ip_protocol == "tcp" if r.security_group_id == aws_security_group.node.id])
    error_message = "the nodes must accept those ports from the bench host's group only, one port per rule, over tcp: nodes never talk to each other"
  }
  assert {
    condition = alltrue([
      for description in concat(
        [for group in [aws_security_group.bench_host, aws_security_group.node_host, aws_security_group.node, aws_security_group.valkey[0], aws_security_group.endpoints] : group.description],
        [for rule in aws_vpc_security_group_ingress_rule.allowed : rule.description],
        [for rule in aws_vpc_security_group_egress_rule.everywhere : rule.description],
      ) : can(regex("^[a-zA-Z0-9. _:/()#,@\\[\\]+=&;{}!$*-]*$", description))
    ])
    error_message = "EC2 refuses a security group or rule description outside its charset: no apostrophe or other character beyond a-zA-Z0-9. _-:/()#,@[]+=&;{}!$*"
  }
}

run "the_backend_is_reached_only_from_the_hot_path_groups_on_6379" {
  command = apply

  assert {
    condition     = toset([for r in values(aws_vpc_security_group_ingress_rule.allowed) : r.referenced_security_group_id if r.security_group_id == aws_security_group.valkey[0].id]) == toset([aws_security_group.node.id, aws_security_group.bench_host.id])
    error_message = "the cache must accept the nodes' group and the bench host's group and no other source"
  }
  assert {
    condition     = alltrue([for r in values(aws_vpc_security_group_ingress_rule.allowed) : r.from_port == 6379 && r.to_port == 6379 && r.ip_protocol == "tcp" if r.security_group_id == aws_security_group.valkey[0].id])
    error_message = "the cache must accept 6379 over tcp and nothing else"
  }
  assert {
    condition     = toset(aws_elasticache_replication_group.bench[0].security_group_ids) == toset([aws_security_group.valkey[0].id])
    error_message = "the cache must wear the cache group alone"
  }
}

run "the_cache_is_valkey_with_cluster_mode_disabled_tls_rbac_and_noeviction" {
  command = apply

  assert {
    condition     = aws_elasticache_replication_group.bench[0].engine == "valkey" && startswith(aws_elasticache_replication_group.bench[0].engine_version, "8.")
    error_message = "Valkey 8.x"
  }
  assert {
    condition     = aws_elasticache_replication_group.bench[0].cluster_mode == "disabled" && aws_elasticache_replication_group.bench[0].num_cache_clusters == 1 && !aws_elasticache_replication_group.bench[0].automatic_failover_enabled
    error_message = "cluster mode disabled, one primary and no replica by default"
  }
  assert {
    condition     = aws_elasticache_replication_group.bench[0].node_type == "cache.t4g.medium" && var.node_type == "cache.t4g.medium"
    error_message = "the cache type defaults to the one the spec names"
  }
  assert {
    condition     = aws_elasticache_replication_group.bench[0].transit_encryption_enabled && aws_elasticache_replication_group.bench[0].transit_encryption_mode == "required" && aws_elasticache_replication_group.bench[0].at_rest_encryption_enabled
    error_message = "TLS in transit must be required"
  }
  assert {
    condition     = aws_elasticache_replication_group.bench[0].snapshot_retention_limit == 0
    error_message = "snapshots are off"
  }
  assert {
    condition     = aws_elasticache_replication_group.bench[0].port == 6379
    error_message = "the cache listens on 6379"
  }
  assert {
    condition     = aws_elasticache_parameter_group.bench[0].family == "valkey8" && one([for p in aws_elasticache_parameter_group.bench[0].parameter : p.value if p.name == "maxmemory-policy"]) == "noeviction"
    error_message = "the parameter group must set maxmemory-policy to noeviction: ElastiCache refuses CONFIG, so a node cannot check it"
  }
  assert {
    condition     = aws_elasticache_replication_group.bench[0].parameter_group_name == aws_elasticache_parameter_group.bench[0].name
    error_message = "the cache must use that parameter group"
  }
  assert {
    condition     = toset(aws_elasticache_replication_group.bench[0].user_group_ids) == toset([aws_elasticache_user_group.bench[0].user_group_id])
    error_message = "the cache must be guarded by the user group"
  }
  assert {
    condition     = aws_elasticache_user.default[0].user_name == "default" && aws_elasticache_user.default[0].access_string == "off ~keys* -@all +get"
    error_message = "the mandatory default user must be switched off, written in the canonical form the API stores"
  }
  assert {
    condition     = [for mode in aws_elasticache_user.default[0].authentication_mode : mode.type] == ["password"]
    error_message = "Valkey refuses no-password-required: the switched-off default user carries an unused password"
  }
  assert {
    condition     = toset(aws_elasticache_user_group.bench[0].user_ids) == toset([aws_elasticache_user.default[0].user_id, aws_elasticache_user.node[0].user_id, aws_elasticache_user.bench_admin[0].user_id, aws_elasticache_user.bench_runner[0].user_id])
    error_message = "the group holds the switched-off default and the three users, and no other"
  }
}

run "each_user_has_the_rule_of_its_role_and_no_wider" {
  command = apply

  assert {
    condition     = aws_elasticache_user.node[0].access_string == "on ~ostrel:* resetchannels &ostrel:* -@all +@read +@write +@scripting +@pubsub +@connection -@dangerous +info +time +config|get"
    error_message = "the nodes' user must have the operations guide's rule exactly, over the key prefix"
  }
  assert {
    condition     = aws_elasticache_user.bench_admin[0].access_string == "on ~ostrel:* ~bench-* -@all +@connection -@dangerous +info +scan +unlink"
    error_message = "bench-admin may connect without the dangerous commands (CLIENT KILL and PAUSE), read INFO, scan, and unlink keys of the node prefix and of the harness's own prefix, and nothing else"
  }
  assert {
    condition     = aws_elasticache_user.bench_runner[0].access_string == "on ~bench-* resetchannels &bench-* -@all +@read +@write +@scripting +@pubsub +@connection -@dangerous -script|flush -script|kill -function +info +time +config|get"
    error_message = "the harness's user has the nodes' rule over the harness's own prefix, which the in-process benchmarks use, minus the commands that reach the nodes' scripts and functions, and cannot touch a node's keys"
  }
  assert {
    condition     = alltrue([for u in [aws_elasticache_user.node[0], aws_elasticache_user.bench_admin[0], aws_elasticache_user.bench_runner[0]] : length(regexall("\\+@connection -@dangerous", u.access_string)) == 1])
    error_message = "every user that may connect has the dangerous commands taken away straight after, which is what removes CLIENT KILL, CLIENT PAUSE and CLIENT LIST"
  }
  assert {
    condition     = alltrue([for u in [aws_elasticache_user.node[0], aws_elasticache_user.bench_admin[0], aws_elasticache_user.bench_runner[0]] : u.engine == "valkey" && one(u.authentication_mode).type == "password" && !strcontains(u.access_string, "~*") && !strcontains(u.access_string, "+flush") && !strcontains(u.access_string, "+script|flush") && !strcontains(u.access_string, "+@all") && !strcontains(u.access_string, "+@admin") && !strcontains(u.access_string, "+@dangerous")])
    error_message = "each user authenticates by password, on Valkey, and has no all-keys pattern, no flush command granted and no +@all, +@admin or +@dangerous"
  }
}

run "the_urls_the_nodes_and_the_bench_host_hold_use_tls_and_their_own_user" {
  command = apply

  assert {
    condition     = startswith(aws_secretsmanager_secret_version.bench["node_backend_url"].secret_string, "rediss://ostrel-node:") && endswith(aws_secretsmanager_secret_version.bench["node_backend_url"].secret_string, ":6379")
    error_message = "the nodes' URL is a rediss:// URL of the nodes' user"
  }
  assert {
    condition     = startswith(aws_secretsmanager_secret_version.bench["bench_admin_url"].secret_string, "rediss://bench-admin:") && startswith(aws_secretsmanager_secret_version.bench["bench_runner_url"].secret_string, "rediss://bench-runner:")
    error_message = "the bench host's two URLs are rediss:// URLs of its two users"
  }
  assert {
    condition     = toset(keys(aws_secretsmanager_secret.bench)) == toset(["node_backend_url", "signing_keys", "bench_admin_url", "bench_runner_url", "client_secret", "admin_client_secret"])
    error_message = "exactly these six secrets"
  }
}

run "every_secret_is_destroyed_at_once" {
  command = apply

  assert {
    condition     = alltrue([for s in values(aws_secretsmanager_secret.bench) : s.recovery_window_in_days == 0])
    error_message = "a recovery window of 0 on every secret, so that a destroy followed by an apply succeeds"
  }
  assert {
    condition     = length(regexall("resource \"aws_secretsmanager_secret\" ", file("${path.module}/secrets.tf"))) == 1
    error_message = "every secret is one resource, so that the line above covers all of them"
  }
}

run "the_nodes_are_three_hosts_and_three_tasks_one_to_a_host" {
  command = apply

  assert {
    condition     = length(aws_instance.node_host) == 3 && output.node_task_count == 3
    error_message = "three hosts and three tasks"
  }
  assert {
    condition     = alltrue([for h in aws_instance.node_host : h.instance_type == "c7i.large" && h.ami == "ami-node-x86" && h.subnet_id == aws_subnet.private.id])
    error_message = "x86_64 hosts are c7i.large on the ECS-optimised AMI of that architecture, in the private subnet"
  }
  assert {
    condition     = data.aws_ssm_parameter.node_ami.name == "/aws/service/ecs/optimized-ami/amazon-linux-2023/recommended/image_id"
    error_message = "the x86_64 AMI is read from the ECS-optimised Amazon Linux 2023 parameter"
  }
  assert {
    condition     = aws_ecs_service.node.desired_count == 0 && aws_ecs_service.node.launch_type == "EC2"
    error_message = "the service is created at zero tasks, and runs on EC2"
  }
  assert {
    condition     = length([for c in aws_ecs_service.node.placement_constraints : c if c.type == "distinctInstance"]) == 1
    error_message = "one task to a host: distinctInstance placement"
  }
  assert {
    condition     = one(aws_ecs_service.node.service_registries).registry_arn == aws_service_discovery_service.nodes.arn
    error_message = "the tasks register in Cloud Map"
  }
  assert {
    condition     = aws_service_discovery_service.nodes.dns_config[0].routing_policy == "MULTIVALUE" && one(aws_service_discovery_service.nodes.dns_config[0].dns_records).type == "A"
    error_message = "Cloud Map answers with a multivalue A record for each task"
  }
  assert {
    condition     = length(aws_service_discovery_service.nodes.health_check_custom_config) == 0
    error_message = "the discovery service declares no custom health check: the API stores nothing for the empty block, so declaring it replaces the service on every later apply"
  }
  assert {
    condition     = alltrue([for h in aws_instance.node_host : h.vpc_security_group_ids == toset([aws_security_group.node_host.id])])
    error_message = "the hosts wear the hosts' group"
  }
  assert {
    condition     = one(aws_ecs_service.node.network_configuration).security_groups == toset([aws_security_group.node.id]) && !one(aws_ecs_service.node.network_configuration).assign_public_ip
    error_message = "the tasks wear the nodes' group and no public address"
  }
}

run "the_node_task_runs_the_released_image_with_the_limits_of_the_guide" {
  command = apply

  assert {
    condition     = aws_ecs_task_definition.node.network_mode == "awsvpc" && aws_ecs_task_definition.node.cpu == "2048" && aws_ecs_task_definition.node.memory == "3500" && toset(aws_ecs_task_definition.node.requires_compatibilities) == toset(["EC2"])
    error_message = "awsvpc, 2048 CPU units, 3500 MiB, on EC2"
  }
  assert {
    condition     = one(aws_ecs_task_definition.node.runtime_platform).cpu_architecture == "X86_64" && one(aws_ecs_task_definition.node.runtime_platform).operating_system_family == "LINUX"
    error_message = "the task's CPU architecture follows node_arch"
  }
  assert {
    condition     = one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.image if c.name == "ostrel"]) == "ghcr.io/naharoo/ostrel:0.1.0"
    error_message = "the node runs the pinned released image"
  }
  assert {
    condition     = one([for c in jsondecode(aws_ecs_task_definition.migrate.container_definitions) : c.image if c.name == "ostrel"]) == "ghcr.io/naharoo/ostrel:0.1.0"
    error_message = "the migrate task runs the same image"
  }
  assert {
    condition     = one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.command if c.name == "ostrel"]) == ["serve", "--config", "/etc/ostrel/ostrel.yaml", "--log-level", "info"] && one([for c in jsondecode(aws_ecs_task_definition.migrate.container_definitions) : c.command if c.name == "ostrel"]) == ["migrate", "--config", "/etc/ostrel/ostrel.yaml"]
    error_message = "serve for the node, migrate for the migrate task, both from the file the init container wrote"
  }
  assert {
    condition     = one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.ulimits if c.name == "ostrel"])[0] == { name = "nofile", softLimit = 1048576, hardLimit = 1048576 } && one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.stopTimeout if c.name == "ostrel"]) == 45
    error_message = "nofile 1048576 and a stop timeout of 45 s"
  }
  assert {
    condition     = !anytrue([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : can(c.healthCheck)])
    error_message = "no container health check: the image has no command to run one"
  }
  assert {
    condition     = toset([for p in one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.portMappings if c.name == "ostrel"]) : p.containerPort]) == toset([7700, 7710, 7790, 9090])
    error_message = "the four ports of the node"
  }
  assert {
    condition     = { for s in one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.secrets if c.name == "ostrel"]) : s.name => s.valueFrom } == { OSTREL_REDIS_URL = aws_secretsmanager_secret.bench["node_backend_url"].arn, OSTREL_SIGNING_KEYS = aws_secretsmanager_secret.bench["signing_keys"].arn }
    error_message = "the nodes' Backend URL and the shared signing keys come from Secrets Manager, and nothing else is a secret of the node"
  }
  assert {
    condition     = alltrue([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.logConfiguration.logDriver == "awslogs" && c.logConfiguration.options["awslogs-group"] == aws_cloudwatch_log_group.bench.name])
    error_message = "every container logs to the one group with the awslogs driver"
  }
  assert {
    condition     = aws_cloudwatch_log_group.bench.retention_in_days == 7
    error_message = "seven days of retention"
  }
}

run "the_config_reaches_the_node_through_an_init_container_pinned_by_digest" {
  command = apply

  assert {
    condition     = can(regex("@sha256:[0-9a-f]{64}$", one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.image if c.name == "config-init"])))
    error_message = "the init container's image is pinned by digest"
  }
  assert {
    condition     = !one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.essential if c.name == "config-init"])
    error_message = "the init container is not essential"
  }
  assert {
    condition     = one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.dependsOn if c.name == "ostrel"]) == [{ containerName = "config-init", condition = "SUCCESS" }]
    error_message = "the node waits for the init container to succeed"
  }
  assert {
    condition     = one([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : c.mountPoints if c.name == "ostrel"]) == [{ sourceVolume = "config", containerPath = "/etc/ostrel", readOnly = true }]
    error_message = "the node mounts the task's volume read-only at /etc/ostrel"
  }
  assert {
    condition     = length(aws_ecs_task_definition.node.volume) == 1 && one(aws_ecs_task_definition.node.volume).name == "config" && one(aws_ecs_task_definition.node.volume).host_path == null
    error_message = "the volume is task-scoped: it has no host path"
  }
}

run "the_deployed_config_is_the_one_the_benchmarks_need_and_holds_no_secret" {
  command = apply

  assert {
    condition     = yamldecode(output.node_config).control.ui.enabled == false && yamldecode(output.node_config).auth.authz.default_call == "true" && yamldecode(output.node_config).auth.authz.default_serve == "true"
    error_message = "the UI is off and every client may call and serve"
  }
  assert {
    condition     = yamldecode(output.node_config).listeners[0].max_connections == 25000 && yamldecode(output.node_config).listeners[0].bind == "0.0.0.0:7700" && yamldecode(output.node_config).listeners[0].kind == "grpc"
    error_message = "the grpc listener allows more than 20000 connections beside the Responders' and the harness's own"
  }
  assert {
    condition     = one([for l in yamldecode(output.node_config).listeners : l.bind if l.kind == "http"]) == "0.0.0.0:7710" && one([for l in yamldecode(output.node_config).listeners : l.require_client_auth if l.kind == "http"])
    error_message = "an HTTP listener on 7710 with client auth"
  }
  assert {
    condition     = yamldecode(output.node_config).auth.client.token_rate_per_second == 1000 && yamldecode(output.node_config).auth.client.token_burst == 2000
    error_message = "the token endpoint's limits are raised above what one bench host asks"
  }
  assert {
    condition     = yamldecode(output.node_config).auth.control.roles.admin == "control.subject == 'bench-admin'" && one(yamldecode(output.node_config).auth.control.issuers).jwks_uri == "http://127.0.0.1:7700/.well-known/jwks.json" && one(yamldecode(output.node_config).auth.control.issuers).issuer == yamldecode(output.node_config).auth.client.issuer
    error_message = "the control issuer is the cluster's own client issuer, read from the node's own loopback, and bench-admin is the admin"
  }
  assert {
    condition     = yamldecode(output.node_config).backend.redis.url_env == "OSTREL_REDIS_URL" && yamldecode(output.node_config).backend.redis.key_prefix == "ostrel:" && yamldecode(output.node_config).auth.client.signing_keys_env == "OSTREL_SIGNING_KEYS"
    error_message = "the Backend URL and the signing keys are named by environment variable, and the key prefix is the one the users' rules are written over"
  }
  assert {
    condition     = yamldecode(output.node_config).defaults.op_policy.retry.max_attempts == 2 && yamldecode(output.node_config).defaults.op_policy.retry.backoff.initial == "500ms" && yamldecode(output.node_config).defaults.op_policy.timeout == "3600000ms"
    error_message = "the retry policy and the op timeout the local rig sets for the benchmarks it allows"
  }
  assert {
    condition     = yamldecode(output.node_config).housekeeping.poll_interval == "250ms" && yamldecode(output.node_config).responders.heartbeat_interval == "300000ms" && yamldecode(output.node_config).responders.lease_ttl == "10800000ms"
    error_message = "the claim poll, heartbeat and lease of the local rig"
  }
  assert {
    condition     = toset([for c in yamldecode(output.node_config).auth.client.clients : c.id]) == toset(["bench", "bench-admin"])
    error_message = "two clients: the benchmarks' and the control port's"
  }
  assert {
    condition     = !strcontains(output.node_config, var.client_secret) && !strcontains(output.node_config, var.admin_client_secret) && !strcontains(output.node_config, "rediss://") && !strcontains(output.node_config, var.signing_keys) && strcontains(output.node_config, var.client_secret_hash) && strcontains(output.node_config, var.admin_client_secret_hash)
    error_message = "the config holds the clients' hashes and none of the secrets"
  }
  assert {
    condition     = output.node_config == file("${path.module}/tests/fixtures/node-config.yaml")
    error_message = "the config tofu renders for these inputs is the fixture the gate gives to ostrel config check"
  }
}

run "the_bench_host_is_x86_64_in_the_private_subnet_with_no_way_in" {
  command = apply

  assert {
    condition     = aws_instance.bench_host.instance_type == "c7i.4xlarge" && aws_instance.bench_host.ami == "ami-bench-host" && data.aws_ssm_parameter.bench_host_ami.name == "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64"
    error_message = "a c7i.4xlarge on Amazon Linux 2023 for x86_64, whichever architecture the nodes run"
  }
  assert {
    condition     = !can(regex("key_name", file("${path.module}/bench_host.tf"))) && !can(regex("key_name", file("${path.module}/ecs.tf")))
    error_message = "no instance names a key pair: nobody holds a private key, and nothing is open to use one"
  }
  assert {
    condition     = aws_instance.bench_host.subnet_id == aws_subnet.private.id && !aws_instance.bench_host.associate_public_ip_address && toset(aws_instance.bench_host.vpc_security_group_ids) == toset([aws_security_group.bench_host.id])
    error_message = "private subnet, no public address, the bench host's group"
  }
  assert {
    condition     = one(aws_instance.bench_host.metadata_options).http_tokens == "required" && one(aws_instance.bench_host.root_block_device).encrypted
    error_message = "IMDSv2 only and an encrypted disk"
  }
  assert {
    condition     = one(aws_instance.bench_host.metadata_options).http_put_response_hop_limit == 1 && alltrue([for h in aws_instance.node_host : one(h.metadata_options).http_put_response_hop_limit == 1 && one(h.metadata_options).http_tokens == "required"])
    error_message = "every host's instance metadata answers one hop only, so that no container on it reaches the host's role"
  }
  assert {
    condition     = alltrue([for h in aws_instance.node_host : strcontains(h.user_data, "ECS_AWSVPC_BLOCK_IMDS=true")])
    error_message = "the ECS agent of a node host blocks the tasks' route to the instance metadata service"
  }
  assert {
    condition     = length(regexall("ignore_changes += \\[ami\\]", file("${path.module}/bench_host.tf"))) == 1 && length(regexall("ignore_changes += \\[ami\\]", file("${path.module}/ecs.tf"))) == 1
    error_message = "a newer image than the one the host booted does not replace the host at the next apply: ignore_changes on the AMI of the bench host and of the node hosts"
  }
  assert {
    condition     = aws_instance.bench_host.user_data_replace_on_change
    error_message = "a change to the bench host's cloud-init or scripts replaces it, because cloud-init runs once and a host that kept its first boot would run scripts that are not the repository's"
  }
  assert {
    condition     = length(aws_instance.bench_host.user_data) < 16384
    error_message = "EC2 takes 16 KB of user data: the rendered cloud-init must stay under it"
  }
  assert {
    condition     = strcontains(aws_instance.bench_host.user_data, "nofile") && strcontains(aws_instance.bench_host.user_data, "1048576") && strcontains(aws_instance.bench_host.user_data, "net.ipv4.ip_local_port_range = 1024 65535") && strcontains(aws_instance.bench_host.user_data, "net.core.somaxconn") && strcontains(aws_instance.bench_host.user_data, "net.ipv4.tcp_mem")
    error_message = "cloud-init raises nofile, the port range, somaxconn and the TCP memory limits"
  }
  assert {
    condition     = alltrue([for tool in ["rustup", "just", "protoc", "rsync", "gcc"] : strcontains(aws_instance.bench_host.user_data, tool)]) && !strcontains(aws_instance.bench_host.user_data, "docker")
    error_message = "cloud-init installs rustup, just, protoc, rsync and a C toolchain, and no Docker"
  }
}

run "the_reset_is_a_command_of_the_bench_host_over_the_prefix_and_nothing_outside_it" {
  command = apply

  assert {
    condition     = output.reset_command == "/usr/local/bin/bench-cluster reset"
    error_message = "the remote rig is given one command to reset with"
  }
  assert {
    condition     = strcontains(aws_instance.bench_host.user_data, "BENCH_UNLINK_PREFIXES=\"ostrel: bench-\"") && strcontains(aws_instance.bench_host.user_data, "BENCH_NODE_DESIRED_COUNT=\"3\"")
    error_message = "the host's environment names the prefixes the reset unlinks, the nodes' and the harness's own, and the count the service returns to"
  }
  assert {
    condition     = !strcontains(file("${path.module}/scripts/bench-cluster.sh"), "FLUSH") && !strcontains(file("${path.module}/scripts/bench-cluster.sh"), "flush")
    error_message = "the reset never flushes: it unlinks the keys under a prefix"
  }
}

run "cloud_init_is_valid_and_writes_the_scripts_that_are_in_the_repository_and_the_environment_they_read" {
  command = apply

  assert {
    condition     = toset([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f.path]) == toset(["/etc/ostrel-bench/bench.env", "/usr/local/lib/ostrel-bench/bench-cluster.sh", "/usr/local/lib/ostrel-bench/bench-env.sh", "/usr/local/bin/bench-cluster", "/usr/local/bin/bench-env", "/etc/sysctl.d/90-ostrel-bench.conf", "/etc/security/limits.d/90-ostrel-bench.conf"])
    error_message = "cloud-init is YAML that writes these seven files"
  }
  assert {
    condition     = one([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f.content if f.path == "/usr/local/lib/ostrel-bench/bench-cluster.sh"]) == base64gzip(file("${path.module}/scripts/bench-cluster.sh")) && one([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f.content if f.path == "/usr/local/lib/ostrel-bench/bench-env.sh"]) == base64gzip(file("${path.module}/scripts/bench-env.sh")) && length([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f if f.path == "/usr/local/lib/ostrel-bench/bench-cluster.sh" && f.encoding == "gz+b64"]) == 1 && length([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f if f.path == "/usr/local/lib/ostrel-bench/bench-env.sh" && f.encoding == "gz+b64"]) == 1
    error_message = "the scripts on the host are the scripts of the repository, byte for byte, both declared gz+b64 and compressed under EC2's 16 KB of user data"
  }
  assert {
    condition     = length(yamldecode(aws_instance.bench_host.user_data).runcmd) == 1 && yamldecode(aws_instance.bench_host.user_data).runcmd[0][0] == "sh" && yamldecode(aws_instance.bench_host.user_data).runcmd[0][1] == "-ec"
    error_message = "the host's commands are one sh -e script: a failed step ends it and fails cloud-init status --wait, which up reads"
  }
  assert {
    condition     = endswith(trimspace(yamldecode(aws_instance.bench_host.user_data).runcmd[0][2]), "touch /var/lib/ostrel-bench/ready")
    error_message = "the ready marker is the script's last command, touched only when every step before it succeeded"
  }
  assert {
    condition     = { for line in split("\n", trimspace(one([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f.content if f.path == "/etc/ostrel-bench/bench.env"]))) : split("=", line)[0] => trimsuffix(trimprefix(join("=", slice(split("=", line), 1, length(split("=", line)))), "\""), "\"") } == { BENCH_REGION = "us-east-1", BENCH_CLUSTER = "ostrel-bench", BENCH_SERVICE = "ostrel-bench-nodes", BENCH_MIGRATE_FAMILY = "ostrel-bench-migrate", BENCH_SUBNET_ID = "subnet-private", BENCH_SECURITY_GROUP_ID = "sg-node", BENCH_NODE_DESIRED_COUNT = "3", BENCH_BACKEND = "redis", BENCH_UNLINK_PREFIXES = "ostrel: bench-", BENCH_ADMIN_URL_SECRET = "ostrel-bench/bench_admin_url", BENCH_RUNNER_URL_SECRET = "ostrel-bench/bench_runner_url", BENCH_CLIENT_SECRET_SECRET = "ostrel-bench/client_secret", BENCH_ADMIN_CLIENT_SECRET_SECRET = "ostrel-bench/admin_client_secret", BENCH_NODES_NAME = "nodes.ostrel-bench.internal", BENCH_KEY_PREFIX = "ostrel:", BENCH_HARNESS_KEY_PREFIX = "bench-remote:", BENCH_HARNESS = "/home/ec2-user/ostrel/target/release/ostrel-bench" }
    error_message = "the host's environment is exactly the names the scripts read, by secret name and not by ARN"
  }
}

run "the_in_process_benchmarks_keyspace_is_the_runners_to_write_the_resets_to_unlink_and_not_the_nodes" {
  command = apply

  assert {
    condition = alltrue([for env in [{ for line in split("\n", trimspace(one([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f.content if f.path == "/etc/ostrel-bench/bench.env"]))) : split("=", line)[0] => trimsuffix(trimprefix(join("=", slice(split("=", line), 1, length(split("=", line)))), "\""), "\"") }] :
      startswith(env.BENCH_HARNESS_KEY_PREFIX, "bench-") && endswith(env.BENCH_HARNESS_KEY_PREFIX, ":")
      && length(regexall("~([^ *]+)\\*", aws_elasticache_user.bench_runner[0].access_string)) == 1
      && alltrue([for pattern in regexall("~([^ *]+)\\*", aws_elasticache_user.bench_runner[0].access_string) : startswith(env.BENCH_HARNESS_KEY_PREFIX, pattern[0])])
      && alltrue([for channel in regexall("&([^ *]+)\\*", aws_elasticache_user.bench_runner[0].access_string) : startswith(env.BENCH_HARNESS_KEY_PREFIX, channel[0])])
    ])
    error_message = "the prefix the runbook gives the harness's in-process benchmarks must begin with bench-, end in a colon, and lie under the one key pattern and the one channel pattern of the bench-runner user, which is the user whose url the harness holds"
  }
  assert {
    condition = alltrue([for env in [{ for line in split("\n", trimspace(one([for f in yamldecode(aws_instance.bench_host.user_data).write_files : f.content if f.path == "/etc/ostrel-bench/bench.env"]))) : split("=", line)[0] => trimsuffix(trimprefix(join("=", slice(split("=", line), 1, length(split("=", line)))), "\""), "\"") }] :
      anytrue([for unlinked in split(" ", env.BENCH_UNLINK_PREFIXES) : startswith(env.BENCH_HARNESS_KEY_PREFIX, unlinked)])
      && anytrue([for pattern in regexall("~([^ *]+)\\*", aws_elasticache_user.bench_admin[0].access_string) : startswith(env.BENCH_HARNESS_KEY_PREFIX, pattern[0])])
      && !startswith(env.BENCH_HARNESS_KEY_PREFIX, env.BENCH_KEY_PREFIX)
      && !startswith(env.BENCH_KEY_PREFIX, env.BENCH_HARNESS_KEY_PREFIX)
    ])
    error_message = "what the in-process benchmarks leave under their prefix is reclaimed by an unlink the reset runs and the bench-admin user may run, and it is never the nodes' keys"
  }
}

run "the_agent_role_trusts_the_variable_and_nothing_wider" {
  command = apply

  assert {
    condition     = aws_iam_role.agent.name == "ostrel-bench-agent"
    error_message = "the role is called ostrel-bench-agent"
  }
  assert {
    condition     = length(jsondecode(aws_iam_role.agent.assume_role_policy).Statement) == 1 && jsondecode(aws_iam_role.agent.assume_role_policy).Statement[0].Action == "sts:AssumeRole" && jsondecode(aws_iam_role.agent.assume_role_policy).Statement[0].Effect == "Allow" && jsondecode(aws_iam_role.agent.assume_role_policy).Statement[0].Principal == { AWS = var.agent_trusted_role_arn }
    error_message = "the trust policy has one statement, that lets the role of the variable assume it, and no condition-free wildcard"
  }
  assert {
    condition     = !strcontains(aws_iam_role.agent.assume_role_policy, "*")
    error_message = "the trust policy holds no wildcard"
  }
  assert {
    condition     = toset(flatten([for s in jsondecode(aws_iam_role_policy.agent.policy).Statement : s.Action])) == toset(["ssm:StartSession", "ssm:TerminateSession", "ssm:ResumeSession", "ssm:DescribeSessions", "ssm:GetConnectionStatus", "ec2-instance-connect:SendSSHPublicKey", "ec2:DescribeInstances", "ecs:UpdateService", "ecs:RunTask", "ecs:DescribeServices", "ecs:DescribeClusters", "ecs:DescribeTasks", "ecs:ListTasks", "ecs:ListServices", "ecs:DescribeTaskDefinition", "iam:PassRole", "logs:GetLogEvents", "logs:FilterLogEvents", "logs:DescribeLogStreams", "logs:DescribeLogGroups", "elasticache:DescribeReplicationGroups", "elasticache:DescribeCacheClusters", "rds:DescribeDBInstances", "cloudwatch:GetMetricData", "cloudwatch:GetMetricStatistics", "cloudwatch:ListMetrics"])
    error_message = "the agent may do exactly what the plan lists, and no action more"
  }
  assert {
    condition     = one([for s in jsondecode(aws_iam_role_policy.agent.policy).Statement : s.Resource if contains(flatten([s.Action]), "ecs:RunTask")]) == "${aws_ecs_task_definition.migrate.arn_without_revision}:*"
    error_message = "ecs:RunTask is allowed on the migrate task definition only"
  }
  assert {
    condition     = one([for s in jsondecode(aws_iam_role_policy.agent.policy).Statement : s.Resource if contains(flatten([s.Action]), "iam:PassRole")]) == toset([aws_iam_role.execution.arn]) || one([for s in jsondecode(aws_iam_role_policy.agent.policy).Statement : s.Resource if contains(flatten([s.Action]), "iam:PassRole")]) == aws_iam_role.execution.arn
    error_message = "iam:PassRole is allowed on the task execution role only"
  }
  assert {
    condition     = one([for s in jsondecode(aws_iam_role_policy.agent.policy).Statement : s.Resource if contains(flatten([s.Action]), "ssm:ResumeSession")]) == "arn:aws:ssm:*:*:session/$${aws:userid}-*"
    error_message = "a session may be resumed when it is the caller's own"
  }
  assert {
    condition     = toset(flatten([for s in jsondecode(aws_iam_role_policy.agent.policy).Statement : s.Resource if contains(flatten([s.Action]), "ssm:StartSession")])) == toset([aws_instance.bench_host.arn, "arn:aws:ssm:us-east-1::document/AWS-StartSSHSession"])
    error_message = "a session may start on the bench host and with the SSH document only"
  }
  assert {
    condition     = toset(flatten([for s in jsondecode(aws_iam_role_policy.agent.policy).Statement : s.Resource if contains(flatten([s.Action]), "ec2-instance-connect:SendSSHPublicKey")])) == toset([aws_instance.bench_host.arn])
    error_message = "an Instance Connect key may be sent to the bench host only"
  }
  assert {
    condition     = toset(one([for s in jsondecode(aws_iam_role_policy.bench_host.policy).Statement : s.Resource if contains(flatten([s.Action]), "secretsmanager:GetSecretValue")])) == toset([for k in ["bench_admin_url", "bench_runner_url", "client_secret", "admin_client_secret"] : aws_secretsmanager_secret.bench[k].arn])
    error_message = "the host reads the harness's four secrets and neither the nodes' URL nor the signing keys"
  }
}

run "every_resource_that_takes_tags_is_tagged_with_the_project" {
  command = apply

  assert {
    condition     = alltrue([for t in [aws_vpc.bench.tags, aws_subnet.private.tags, aws_subnet.public.tags, aws_internet_gateway.bench.tags, aws_eip.nat.tags, aws_nat_gateway.bench.tags, aws_route_table.private.tags, aws_route_table.public.tags, aws_security_group.bench_host.tags, aws_security_group.node_host.tags, aws_security_group.node.tags, aws_security_group.valkey[0].tags, aws_security_group.endpoints.tags, aws_elasticache_replication_group.bench[0].tags, aws_elasticache_subnet_group.bench[0].tags, aws_elasticache_parameter_group.bench[0].tags, aws_elasticache_user_group.bench[0].tags, aws_elasticache_user.node[0].tags, aws_elasticache_user.bench_admin[0].tags, aws_elasticache_user.bench_runner[0].tags, aws_elasticache_user.default[0].tags, aws_ecs_cluster.bench.tags, aws_ecs_service.node.tags, aws_ecs_task_definition.node.tags, aws_ecs_task_definition.migrate.tags, aws_cloudwatch_log_group.bench.tags, aws_iam_role.execution.tags, aws_iam_role.container_instance.tags, aws_iam_role.bench_host.tags, aws_iam_role.agent.tags, aws_iam_instance_profile.container_instance.tags, aws_iam_instance_profile.bench_host.tags, aws_instance.bench_host.tags, aws_service_discovery_private_dns_namespace.bench.tags, aws_service_discovery_service.nodes.tags, aws_vpc_endpoint.s3.tags] : t["Project"] == "ostrel-bench"]) && alltrue([for h in aws_instance.node_host : h.tags["Project"] == "ostrel-bench"]) && alltrue([for e in aws_vpc_endpoint.interface : e.tags["Project"] == "ostrel-bench"]) && alltrue([for s in aws_secretsmanager_secret.bench : s.tags["Project"] == "ostrel-bench"])
    error_message = "every resource that takes tags carries Project=ostrel-bench"
  }
}

run "state_encryption_is_enforced_for_state_and_plan_and_the_passphrase_is_not_in_the_project" {
  command = plan

  assert {
    condition     = length(regexall("enforced += true", file("${path.module}/encryption.tf"))) == 2
    error_message = "both the state and the plan must be encrypted, and a run that cannot encrypt them must fail"
  }
  assert {
    condition     = length(flatten([for f in fileset(path.module, "**/*.{tf,tftpl,sh}") : regexall("passphrase *=", file("${path.module}/${f}"))])) == 0
    error_message = "no file of the project holds a passphrase: it comes from TF_ENCRYPTION alone"
  }
}

run "with_valkey_on_there_is_no_database" {
  command = apply

  assert {
    condition     = length(aws_db_instance.bench) == 0 && length(aws_db_subnet_group.bench) == 0 && length(aws_db_parameter_group.bench) == 0 && length(aws_security_group.postgres) == 0 && length(aws_subnet.rds_standby) == 0
    error_message = "a plan with the cache builds nothing of RDS"
  }
  assert {
    condition     = length([for key, rule in aws_vpc_security_group_ingress_rule.allowed : key if startswith(key, "postgres")]) == 0
    error_message = "a plan with the cache opens no database port"
  }
}

run "every_cache_resource_that_became_counted_carries_a_moved_block" {
  command = apply

  assert {
    condition = alltrue(flatten([for address in [
      "aws_elasticache_subnet_group.bench",
      "aws_elasticache_parameter_group.bench",
      "aws_elasticache_user.default",
      "aws_elasticache_user.node",
      "aws_elasticache_user.bench_admin",
      "aws_elasticache_user.bench_runner",
      "aws_elasticache_user_group.bench",
      "aws_elasticache_replication_group.bench",
      ] : [
      strcontains(file("${path.module}/valkey.tf"), "from = ${address}\n"),
      strcontains(file("${path.module}/valkey.tf"), "to   = ${address}[0]\n"),
    ]]))
    error_message = "every cache resource that gained a count carries a moved block, so a state applied before the count plans a move on a cell that keeps the cache (valkey_enabled = true), never a destroy-and-create"
  }
  assert {
    condition     = strcontains(file("${path.module}/security.tf"), "from = aws_security_group.valkey\n") && strcontains(file("${path.module}/security.tf"), "to   = aws_security_group.valkey[0]\n")
    error_message = "the cache's security group gained a count too, and moves with the rest"
  }
}

run "no_file_of_the_module_and_no_value_derived_from_a_default_names_an_account" {
  command = apply

  assert {
    condition     = length(flatten([for f in fileset(path.module, "**/*.{tf,tftpl,sh}") : regexall("[0-9]{12}|AKIA[0-9A-Z]{16}|ASIA[0-9A-Z]{16}", file("${path.module}/${f}"))])) == 0
    error_message = "a file of the module holds a twelve-digit number or an access key id"
  }
  assert {
    condition     = length(flatten([for f in fileset(path.module, "**/*.{tf,tftpl,sh}") : regexall("arn:[a-z-]+:[a-z0-9-]*:[a-z0-9-]*:[0-9]+", file("${path.module}/${f}"))])) == 0
    error_message = "a file of the module holds an ARN with an account field"
  }
  assert {
    condition     = !anytrue([for t in [aws_instance.bench_host.user_data, jsonencode([for c in jsondecode(aws_ecs_task_definition.node.container_definitions) : { for k, v in c : k => v if k != "secrets" }]), jsonencode([for c in jsondecode(aws_ecs_task_definition.migrate.container_definitions) : { for k, v in c : k => v if k != "secrets" }])] : can(regex("[0-9]{12}|arn:aws", t))])
    error_message = "the user data and the task definitions, but for the secrets they point at, hold no account number and no ARN"
  }
}
