locals {
  node_config = templatefile("${path.module}/config/ostrel.yaml.tftpl", {
    backend_kind          = local.backend_kind
    shards                = var.valkey_enabled ? var.valkey_shards : 1
    node_schema           = local.node_schema
    key_prefix            = var.key_prefix
    max_connections       = var.max_connections
    data_port             = local.node_ports.data
    http_port             = local.node_ports.http
    control_port          = local.node_ports.control
    ops_port              = local.node_ports.ops
    token_rate_per_second = 1000
    token_burst           = 2000
    client_id             = "bench"
    admin_id              = "bench-admin"
    client_secret_hash    = var.client_secret_hash
    admin_secret_hash     = var.admin_client_secret_hash
  })

  log_options = {
    awslogs-group         = aws_cloudwatch_log_group.bench.name
    awslogs-region        = var.region
    awslogs-stream-prefix = "node"
  }

  config_init_container = {
    name      = "config-init"
    image     = local.init_image
    essential = false
    command   = ["sh", "-c", "printf '%s' \"$OSTREL_CONFIG_YAML\" > /etc/ostrel/ostrel.yaml"]
    environment = [
      { name = "OSTREL_CONFIG_YAML", value = local.node_config },
    ]
    mountPoints      = [{ sourceVolume = "config", containerPath = "/etc/ostrel", readOnly = false }]
    logConfiguration = { logDriver = "awslogs", options = merge(local.log_options, { awslogs-stream-prefix = "config-init" }) }
  }

  ostrel_container = {
    name      = "ostrel"
    image     = local.image
    essential = true
    dependsOn = [{ containerName = "config-init", condition = "SUCCESS" }]
    mountPoints = [
      { sourceVolume = "config", containerPath = "/etc/ostrel", readOnly = true },
    ]
    ulimits          = [{ name = "nofile", softLimit = 1048576, hardLimit = 1048576 }]
    stopTimeout      = 45
    logConfiguration = { logDriver = "awslogs", options = local.log_options }
    secrets = concat([
      { name = var.rds_enabled ? "OSTREL_POSTGRES_URL" : "OSTREL_REDIS_URL", valueFrom = aws_secretsmanager_secret.bench["node_backend_url"].arn },
      { name = "OSTREL_SIGNING_KEYS", valueFrom = aws_secretsmanager_secret.bench["signing_keys"].arn },
      ], [
      for position in local.shard_positions : { name = "OSTREL_REDIS_URL_${position}", valueFrom = aws_secretsmanager_secret.bench["node_shard_url_${position}"].arn }
    ])
  }

  node_container = merge(local.ostrel_container, {
    command      = ["serve", "--config", "/etc/ostrel/ostrel.yaml", "--log-level", var.log_level]
    portMappings = [for port in values(local.node_ports) : { containerPort = port, protocol = "tcp" }]
  })

  migrate_container = merge(local.ostrel_container, {
    command = ["migrate", "--config", "/etc/ostrel/ostrel.yaml"]
  })
}

resource "aws_ecs_cluster" "bench" {
  name = local.names.cluster

  tags = local.tags
}

resource "aws_cloudwatch_log_group" "bench" {
  name              = "/ostrel-bench"
  retention_in_days = 7

  tags = local.tags
}

resource "aws_ecs_task_definition" "node" {
  family                   = "ostrel-bench-node"
  requires_compatibilities = ["EC2"]
  network_mode             = "awsvpc"
  cpu                      = "2048"
  memory                   = "3500"
  execution_role_arn       = aws_iam_role.execution.arn

  runtime_platform {
    cpu_architecture        = local.architecture.task_cpu_family
    operating_system_family = "LINUX"
  }

  volume {
    name = "config"
  }

  container_definitions = jsonencode([local.config_init_container, local.node_container])

  tags = local.tags

  lifecycle {
    precondition {
      condition     = var.valkey_enabled != var.rds_enabled
      error_message = "The nodes serve one Backend: set exactly one of valkey_enabled and rds_enabled."
    }
    precondition {
      condition     = var.valkey_shards == 1 || var.valkey_enabled
      error_message = "valkey_shards above 1 shards the cache: it needs valkey_enabled."
    }
  }
}

# The same containers with `migrate` as the command: a one-off task the scripts run, never a service.
resource "aws_ecs_task_definition" "migrate" {
  family                   = "ostrel-bench-migrate"
  requires_compatibilities = ["EC2"]
  network_mode             = "awsvpc"
  cpu                      = "256"
  memory                   = "512"
  execution_role_arn       = aws_iam_role.execution.arn

  runtime_platform {
    cpu_architecture        = local.architecture.task_cpu_family
    operating_system_family = "LINUX"
  }

  volume {
    name = "config"
  }

  container_definitions = jsonencode([local.config_init_container, local.migrate_container])

  tags = local.tags
}

# Created at zero tasks: `just bench-aws-up` migrates first and then sets the count, and the service ignores a later
# change to its desired count, which the reset moves.
resource "aws_ecs_service" "node" {
  name            = local.names.service
  cluster         = aws_ecs_cluster.bench.id
  task_definition = aws_ecs_task_definition.node.arn
  launch_type     = "EC2"
  desired_count   = 0

  deployment_minimum_healthy_percent = 0
  deployment_maximum_percent         = 100

  placement_constraints {
    type = "distinctInstance"
  }

  network_configuration {
    subnets          = [aws_subnet.private.id]
    security_groups  = [aws_security_group.node.id]
    assign_public_ip = false
  }

  service_registries {
    registry_arn = aws_service_discovery_service.nodes.arn
  }

  tags = local.tags

  lifecycle {
    ignore_changes = [desired_count]
  }

  depends_on = [aws_instance.node_host]
}

data "aws_ssm_parameter" "node_ami" {
  name = local.architecture.ami_parameter
}

resource "aws_instance" "node_host" {
  count = local.node_count

  ami                    = data.aws_ssm_parameter.node_ami.value
  instance_type          = local.architecture.instance_type
  subnet_id              = aws_subnet.private.id
  vpc_security_group_ids = [aws_security_group.node_host.id]
  iam_instance_profile   = aws_iam_instance_profile.container_instance.name

  user_data = <<-EOT
    #!/bin/bash
    echo "ECS_CLUSTER=${aws_ecs_cluster.bench.name}" >> /etc/ecs/ecs.config
    echo "ECS_ENABLE_CONTAINER_METADATA=true" >> /etc/ecs/ecs.config
    echo "ECS_AWSVPC_BLOCK_IMDS=true" >> /etc/ecs/ecs.config
  EOT

  metadata_options {
    http_tokens                 = "required"
    http_put_response_hop_limit = 1
  }

  root_block_device {
    volume_type = "gp3"
    volume_size = 30
    encrypted   = true
  }

  tags = merge(local.tags, { Name = "ostrel-bench-node-${count.index}" })

  # The image the parameter names today is not the one the host booted: a later apply must not replace a host under a
  # running benchmark for that, and a new image is taken by replacing the host on purpose.
  lifecycle {
    ignore_changes = [ami]
  }
}

resource "aws_service_discovery_private_dns_namespace" "bench" {
  name = local.names.namespace
  vpc  = aws_vpc.bench.id

  tags = local.tags
}

# One A record for each running task's address, answered together; the harness connects to each node directly.
# No health check of any kind: ECS registers and deregisters the records itself, and the API stores nothing for an
# empty `health_check_custom_config`, so declaring the block replaces the service on every later apply — which fails
# while the tasks are registered in it.
resource "aws_service_discovery_service" "nodes" {
  name = "nodes"

  dns_config {
    namespace_id   = aws_service_discovery_private_dns_namespace.bench.id
    routing_policy = "MULTIVALUE"

    dns_records {
      ttl  = 5
      type = "A"
    }
  }

  tags = local.tags
}
