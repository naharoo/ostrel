data "aws_ssm_parameter" "bench_host_ami" {
  name = "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64"
}

locals {
  bench_host_environment = merge(
    {
      BENCH_REGION                     = var.region
      BENCH_CLUSTER                    = aws_ecs_cluster.bench.name
      BENCH_SERVICE                    = aws_ecs_service.node.name
      BENCH_MIGRATE_FAMILY             = aws_ecs_task_definition.migrate.family
      BENCH_SUBNET_ID                  = aws_subnet.private.id
      BENCH_SECURITY_GROUP_ID          = aws_security_group.node.id
      BENCH_NODE_DESIRED_COUNT         = tostring(local.node_count)
      BENCH_BACKEND                    = local.backend_kind
      BENCH_ADMIN_URL_SECRET           = aws_secretsmanager_secret.bench["bench_admin_url"].name
      BENCH_RUNNER_URL_SECRET          = aws_secretsmanager_secret.bench["bench_runner_url"].name
      BENCH_CLIENT_SECRET_SECRET       = aws_secretsmanager_secret.bench["client_secret"].name
      BENCH_ADMIN_CLIENT_SECRET_SECRET = aws_secretsmanager_secret.bench["admin_client_secret"].name
      BENCH_NODES_NAME                 = "${aws_service_discovery_service.nodes.name}.${aws_service_discovery_private_dns_namespace.bench.name}"
      BENCH_HARNESS                    = "/home/ec2-user/ostrel/target/release/ostrel-bench"
    },
    {
      for name, value in {
        BENCH_DROP_SCHEMA_PREFIXES  = join(" ", local.drop_schema_prefixes)
        BENCH_NODE_SCHEMA           = local.node_schema
        BENCH_NODE_ROLE             = local.node_role
        BENCH_NODE_URL_SECRET       = aws_secretsmanager_secret.bench["node_backend_url"].name
        BENCH_HARNESS_SCHEMA_PREFIX = local.harness_schema_prefix
      } : name => value if var.rds_enabled
    },
    {
      for name, value in {
        BENCH_UNLINK_PREFIXES    = join(" ", local.unlink_prefixes)
        BENCH_KEY_PREFIX         = var.key_prefix
        BENCH_HARNESS_KEY_PREFIX = local.harness_keyspace_prefix
      } : name => value if !var.rds_enabled
    },
    # The reset clears every shard: the secrets of the bench-admin URLs of the shards after the first, in their order.
    length(local.shard_positions) > 0 ? {
      BENCH_ADMIN_SHARD_URL_SECRETS = join(" ", [for position in local.shard_positions : aws_secretsmanager_secret.bench["bench_admin_shard_url_${position}"].name])
    } : {},
  )
}

resource "aws_instance" "bench_host" {
  ami                         = data.aws_ssm_parameter.bench_host_ami.value
  instance_type               = "c7i.4xlarge"
  subnet_id                   = aws_subnet.private.id
  vpc_security_group_ids      = [aws_security_group.bench_host.id]
  iam_instance_profile        = aws_iam_instance_profile.bench_host.name
  associate_public_ip_address = false

  user_data = templatefile("${path.module}/cloud-init/bench-host.yaml.tftpl", {
    environment = local.bench_host_environment
    # Compressed: EC2 takes 16 KB of user data, which the scripts alone would exceed as plain base64.
    reset_script   = base64gzip(file("${path.module}/scripts/bench-cluster.sh"))
    env_script     = base64gzip(file("${path.module}/scripts/bench-env.sh"))
    protoc_version = "28.3"
    protoc_sha256  = "0ad949f04a6a174da83cdcbdb36dee0a4925272a5b6d83f79a6bf9852076d53f"
    just_version   = "1.60.0"
    rds_enabled    = var.rds_enabled
    region         = var.region
  })
  user_data_replace_on_change = true

  metadata_options {
    http_tokens                 = "required"
    http_put_response_hop_limit = 1
  }

  root_block_device {
    volume_type = "gp3"
    volume_size = 200
    encrypted   = true
  }

  tags = merge(local.tags, { Name = "ostrel-bench-host" })

  # As the node hosts: a newer image does not replace the host, and with it the sources and results on its disk. A
  # change to its cloud-init or scripts does (user_data_replace_on_change), on purpose: cloud-init runs once, and a host
  # that kept its first boot would run scripts that are not the repository's.
  lifecycle {
    ignore_changes = [ami]
  }
}
