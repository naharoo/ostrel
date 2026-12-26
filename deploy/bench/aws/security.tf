# Nothing takes ingress from a CIDR block, and nothing takes port 22: every rule names the group it comes from.

resource "aws_security_group" "bench_host" {
  name        = "ostrel-bench-host"
  description = "The bench host: no ingress, it is reached by Session Manager"
  vpc_id      = aws_vpc.bench.id

  tags = merge(local.tags, { Name = "ostrel-bench-host" })
}

resource "aws_security_group" "node_host" {
  name        = "ostrel-bench-node-host"
  description = "The EC2 hosts of the nodes: no ingress"
  vpc_id      = aws_vpc.bench.id

  tags = merge(local.tags, { Name = "ostrel-bench-node-host" })
}

resource "aws_security_group" "node" {
  name        = "ostrel-bench-node"
  description = "The tasks of the nodes: only the ports the bench host uses"
  vpc_id      = aws_vpc.bench.id

  tags = merge(local.tags, { Name = "ostrel-bench-node" })
}

# As the cache resources of valkey.tf: the group gained a count when RDS became an alternative, and on a cell that
# keeps the cache (valkey_enabled = true) a state applied before that plans a move, never a destroy-and-create.
moved {
  from = aws_security_group.valkey
  to   = aws_security_group.valkey[0]
}

resource "aws_security_group" "valkey" {
  count = var.valkey_enabled ? 1 : 0

  name        = "ostrel-bench-valkey"
  description = "The cache: the nodes and the bench host on 6379"
  vpc_id      = aws_vpc.bench.id

  tags = merge(local.tags, { Name = "ostrel-bench-valkey" })
}

resource "aws_security_group" "postgres" {
  count = var.rds_enabled ? 1 : 0

  name        = "ostrel-bench-postgres"
  description = "The database: the nodes and the bench host on 5432"
  vpc_id      = aws_vpc.bench.id

  tags = merge(local.tags, { Name = "ostrel-bench-postgres" })
}

resource "aws_security_group" "endpoints" {
  name        = "ostrel-bench-endpoints"
  description = "The interface endpoints: HTTPS from the hosts and the tasks"
  vpc_id      = aws_vpc.bench.id

  tags = merge(local.tags, { Name = "ostrel-bench-endpoints" })
}

locals {
  ingress = merge(
    {
      for name, port in local.node_ports : "node_${name}_from_bench_host" => {
        to     = aws_security_group.node.id
        from   = aws_security_group.bench_host.id
        port   = port
        reason = "The bench host reaches the ${name} port of the node"
      }
    },
    {
      for name, rule in {
        valkey_from_node = {
          from   = aws_security_group.node.id
          reason = "The Backend of the nodes"
        }
        valkey_from_bench_host = {
          from   = aws_security_group.bench_host.id
          reason = "INFO, the in-process benchmarks and the reset"
        }
        } : name => {
        to     = aws_security_group.valkey[0].id
        from   = rule.from
        port   = 6379
        reason = rule.reason
      } if var.valkey_enabled
    },
    {
      for name, rule in {
        postgres_from_node = {
          from   = aws_security_group.node.id
          reason = "The Backend of the nodes"
        }
        postgres_from_bench_host = {
          from   = aws_security_group.bench_host.id
          reason = "The in-process benchmarks, the bootstrap and the schema drops of the reset"
        }
        } : name => {
        to     = aws_security_group.postgres[0].id
        from   = rule.from
        port   = 5432
        reason = rule.reason
      } if var.rds_enabled
    },
    {
      for name, group in {
        bench_host = aws_security_group.bench_host.id
        node_host  = aws_security_group.node_host.id
        node       = aws_security_group.node.id
        } : "endpoints_from_${name}" => {
        to     = aws_security_group.endpoints.id
        from   = group
        port   = 443
        reason = "The control services, from ${name}"
      }
    },
  )
}

resource "aws_vpc_security_group_ingress_rule" "allowed" {
  for_each = local.ingress

  security_group_id            = each.value.to
  referenced_security_group_id = each.value.from
  ip_protocol                  = "tcp"
  from_port                    = each.value.port
  to_port                      = each.value.port
  description                  = each.value.reason

  tags = local.tags
}

resource "aws_vpc_security_group_egress_rule" "everywhere" {
  for_each = {
    bench_host = aws_security_group.bench_host.id
    node_host  = aws_security_group.node_host.id
    node       = aws_security_group.node.id
  }

  security_group_id = each.value
  ip_protocol       = "-1"
  cidr_ipv4         = "0.0.0.0/0"
  description       = "Out through the NAT gateway and the endpoints"

  tags = local.tags
}
