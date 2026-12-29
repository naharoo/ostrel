data "aws_iam_policy" "ecs_container_instance" {
  name = "AmazonEC2ContainerServiceforEC2Role"
}

data "aws_iam_policy" "ssm_core" {
  name = "AmazonSSMManagedInstanceCore"
}

locals {
  assume_by_service = { for service in ["ec2", "ecs-tasks"] : service => jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Action    = "sts:AssumeRole"
      Principal = { Service = "${service}.amazonaws.com" }
    }]
  }) }

  # What the bench host and the agent may both do in ECS: move the service, run the migrate task and nothing else, and
  # read the cluster.
  ecs_control_statements = [
    {
      Effect   = "Allow"
      Action   = ["ecs:UpdateService", "ecs:DescribeServices"]
      Resource = aws_ecs_service.node.arn
    },
    {
      Effect    = "Allow"
      Action    = ["ecs:RunTask"]
      Resource  = "${aws_ecs_task_definition.migrate.arn_without_revision}:*"
      Condition = { ArnEquals = { "ecs:cluster" = aws_ecs_cluster.bench.arn } }
    },
    {
      Effect   = "Allow"
      Action   = ["ecs:DescribeClusters"]
      Resource = aws_ecs_cluster.bench.arn
    },
    {
      Effect    = "Allow"
      Action    = ["ecs:DescribeTasks", "ecs:ListTasks"]
      Resource  = "*"
      Condition = { ArnEquals = { "ecs:cluster" = aws_ecs_cluster.bench.arn } }
    },
    {
      Effect   = "Allow"
      Action   = ["ecs:DescribeTaskDefinition"]
      Resource = "*"
    },
    {
      Effect    = "Allow"
      Action    = ["iam:PassRole"]
      Resource  = aws_iam_role.execution.arn
      Condition = { StringEquals = { "iam:PassedToService" = "ecs-tasks.amazonaws.com" } }
    },
  ]
}

# --- the task execution role: pulls nothing from a private registry, reads the nodes' two secrets, writes the logs.
resource "aws_iam_role" "execution" {
  name               = "ostrel-bench-execution"
  assume_role_policy = local.assume_by_service["ecs-tasks"]

  tags = local.tags
}

resource "aws_iam_role_policy" "execution" {
  name = "nodes"
  role = aws_iam_role.execution.id
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect   = "Allow"
        Action   = ["secretsmanager:GetSecretValue"]
        Resource = concat([aws_secretsmanager_secret.bench["node_backend_url"].arn, aws_secretsmanager_secret.bench["signing_keys"].arn], [for position in local.shard_positions : aws_secretsmanager_secret.bench["node_shard_url_${position}"].arn])
      },
      {
        Effect   = "Allow"
        Action   = ["logs:CreateLogStream", "logs:PutLogEvents"]
        Resource = "${aws_cloudwatch_log_group.bench.arn}:*"
      },
    ]
  })
}

# --- the EC2 hosts of the nodes: the ECS agent and Session Manager.
resource "aws_iam_role" "container_instance" {
  name               = "ostrel-bench-container-instance"
  assume_role_policy = local.assume_by_service["ec2"]

  tags = local.tags
}

resource "aws_iam_role_policy_attachment" "container_instance" {
  for_each = {
    ecs = data.aws_iam_policy.ecs_container_instance.arn
    ssm = data.aws_iam_policy.ssm_core.arn
  }

  role       = aws_iam_role.container_instance.name
  policy_arn = each.value
}

resource "aws_iam_instance_profile" "container_instance" {
  name = "ostrel-bench-container-instance"
  role = aws_iam_role.container_instance.name

  tags = local.tags
}

# --- the bench host: Session Manager, its own secrets, and the same ECS access as the agent.
resource "aws_iam_role" "bench_host" {
  name               = "ostrel-bench-host"
  assume_role_policy = local.assume_by_service["ec2"]

  tags = local.tags
}

resource "aws_iam_role_policy_attachment" "bench_host_ssm" {
  role       = aws_iam_role.bench_host.name
  policy_arn = data.aws_iam_policy.ssm_core.arn
}

resource "aws_iam_role_policy" "bench_host" {
  name = "bench-host"
  role = aws_iam_role.bench_host.id
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = concat(
      # On Postgres the host also reads the nodes' URL: `bench-cluster bootstrap` sets the serving role's password
      # from it, and the master role the host already reads may become the serving role anyway (the bootstrap grants
      # it the membership the schema drops need), so this widens nothing.
      [{
        Effect   = "Allow"
        Action   = ["secretsmanager:GetSecretValue"]
        Resource = [for key in concat(["bench_admin_url", "bench_runner_url", "client_secret", "admin_client_secret"], [for position in local.shard_positions : "bench_admin_shard_url_${position}"], var.rds_enabled ? ["node_backend_url"] : []) : aws_secretsmanager_secret.bench[key].arn]
      }],
      local.ecs_control_statements,
    )
  })
}

resource "aws_iam_instance_profile" "bench_host" {
  name = "ostrel-bench-host"
  role = aws_iam_role.bench_host.name

  tags = local.tags
}

# --- the agent: assumed explicitly by the one role of the variable, never an ambient profile.
resource "aws_iam_role" "agent" {
  name = "ostrel-bench-agent"
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Action    = "sts:AssumeRole"
      Principal = { AWS = var.agent_trusted_role_arn }
    }]
  })

  tags = local.tags
}

resource "aws_iam_role_policy" "agent" {
  name = "agent"
  role = aws_iam_role.agent.id
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = concat(
      [
        {
          Effect   = "Allow"
          Action   = ["ssm:StartSession"]
          Resource = [aws_instance.bench_host.arn, "arn:aws:ssm:${var.region}::document/AWS-StartSSHSession"]
        },
        {
          Effect    = "Allow"
          Action    = ["ssm:TerminateSession"]
          Resource  = "*"
          Condition = { StringLike = { "ssm:resourceTag/aws:ssmmessages:session-id" = ["$${aws:userid}"] } }
        },
        {
          Effect   = "Allow"
          Action   = ["ssm:ResumeSession"]
          Resource = "arn:aws:ssm:*:*:session/$${aws:userid}-*"
        },
        {
          Effect   = "Allow"
          Action   = ["ssm:DescribeSessions", "ssm:GetConnectionStatus"]
          Resource = "*"
        },
        {
          Effect    = "Allow"
          Action    = ["ec2-instance-connect:SendSSHPublicKey"]
          Resource  = aws_instance.bench_host.arn
          Condition = { StringEquals = { "ec2:osuser" = "ec2-user" } }
        },
        {
          Effect   = "Allow"
          Action   = ["ec2:DescribeInstances"]
          Resource = "*"
        },
        {
          Effect   = "Allow"
          Action   = ["ecs:ListServices"]
          Resource = aws_ecs_cluster.bench.arn
        },
        {
          Effect   = "Allow"
          Action   = ["logs:GetLogEvents", "logs:FilterLogEvents", "logs:DescribeLogStreams"]
          Resource = ["${aws_cloudwatch_log_group.bench.arn}:*", aws_cloudwatch_log_group.bench.arn]
        },
        {
          Effect   = "Allow"
          Action   = ["logs:DescribeLogGroups"]
          Resource = "*"
        },
        {
          Effect   = "Allow"
          Action   = ["elasticache:DescribeReplicationGroups", "elasticache:DescribeCacheClusters", "rds:DescribeDBInstances"]
          Resource = "*"
        },
        {
          Effect   = "Allow"
          Action   = ["cloudwatch:GetMetricData", "cloudwatch:GetMetricStatistics", "cloudwatch:ListMetrics"]
          Resource = "*"
        },
      ],
      local.ecs_control_statements,
    )
  })
}
