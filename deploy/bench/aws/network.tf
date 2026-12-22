# One VPC with one zone on the hot path, chosen by its ID. The private subnet holds everything; the public subnet
# holds only the NAT gateway.

data "aws_availability_zone" "hot_path" {
  zone_id = var.availability_zone_id
}

resource "aws_vpc" "bench" {
  cidr_block           = var.vpc_cidr
  enable_dns_support   = true
  enable_dns_hostnames = true

  tags = merge(local.tags, { Name = "ostrel-bench" })
}

resource "aws_subnet" "private" {
  vpc_id               = aws_vpc.bench.id
  cidr_block           = cidrsubnet(var.vpc_cidr, 8, 1)
  availability_zone_id = var.availability_zone_id

  tags = merge(local.tags, { Name = "ostrel-bench-private" })
}

resource "aws_subnet" "public" {
  vpc_id               = aws_vpc.bench.id
  cidr_block           = cidrsubnet(var.vpc_cidr, 8, 0)
  availability_zone_id = var.availability_zone_id

  tags = merge(local.tags, { Name = "ostrel-bench-public" })
}

resource "aws_internet_gateway" "bench" {
  vpc_id = aws_vpc.bench.id

  tags = merge(local.tags, { Name = "ostrel-bench" })
}

resource "aws_eip" "nat" {
  domain = "vpc"

  tags = merge(local.tags, { Name = "ostrel-bench-nat" })
}

resource "aws_nat_gateway" "bench" {
  allocation_id = aws_eip.nat.id
  subnet_id     = aws_subnet.public.id

  tags       = merge(local.tags, { Name = "ostrel-bench" })
  depends_on = [aws_internet_gateway.bench]
}

resource "aws_route_table" "public" {
  vpc_id = aws_vpc.bench.id

  tags = merge(local.tags, { Name = "ostrel-bench-public" })
}

resource "aws_route" "public_to_the_internet" {
  route_table_id         = aws_route_table.public.id
  destination_cidr_block = "0.0.0.0/0"
  gateway_id             = aws_internet_gateway.bench.id
}

resource "aws_route_table_association" "public" {
  subnet_id      = aws_subnet.public.id
  route_table_id = aws_route_table.public.id
}

resource "aws_route_table" "private" {
  vpc_id = aws_vpc.bench.id

  tags = merge(local.tags, { Name = "ostrel-bench-private" })
}

resource "aws_route" "private_through_the_nat" {
  route_table_id         = aws_route_table.private.id
  destination_cidr_block = "0.0.0.0/0"
  nat_gateway_id         = aws_nat_gateway.bench.id
}

resource "aws_route_table_association" "private" {
  subnet_id      = aws_subnet.private.id
  route_table_id = aws_route_table.private.id
}

# The control traffic stays off the NAT: Session Manager, CloudWatch Logs and Secrets Manager through interface
# endpoints, S3 through a gateway endpoint.
resource "aws_vpc_endpoint" "interface" {
  for_each = toset(["ssm", "ssmmessages", "ec2messages", "logs", "secretsmanager"])

  vpc_id              = aws_vpc.bench.id
  service_name        = "com.amazonaws.${var.region}.${each.key}"
  vpc_endpoint_type   = "Interface"
  subnet_ids          = [aws_subnet.private.id]
  security_group_ids  = [aws_security_group.endpoints.id]
  private_dns_enabled = true

  tags = merge(local.tags, { Name = "ostrel-bench-${each.key}" })
}

resource "aws_vpc_endpoint" "s3" {
  vpc_id            = aws_vpc.bench.id
  service_name      = "com.amazonaws.${var.region}.s3"
  vpc_endpoint_type = "Gateway"
  route_table_ids   = [aws_route_table.private.id]

  tags = merge(local.tags, { Name = "ostrel-bench-s3" })
}
