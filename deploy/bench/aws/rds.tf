# The optional Backend: RDS for PostgreSQL, the newest major, one single-AZ instance on gp3 in the hot-path zone, TLS
# forced by the server. The serving and runner roles are not made here: an apply cannot run SQL, so `bench-cluster
# bootstrap` makes them from the bench host as the master role, and the URLs below carry the passwords drawn here.

# Letters and digits only, so a password sits in a URL and in the bootstrap's SQL as it is.
resource "random_password" "role" {
  for_each = var.rds_enabled ? toset(["admin", "node", "runner"]) : toset([])

  length  = 40
  special = false
}

# RDS refuses a subnet group that does not span two zones, even for a single-AZ instance: this subnet exists only to
# satisfy that, and nothing is placed in it.
resource "aws_subnet" "rds_standby" {
  count = var.rds_enabled ? 1 : 0

  vpc_id               = aws_vpc.bench.id
  cidr_block           = cidrsubnet(var.vpc_cidr, 8, 2)
  availability_zone_id = var.rds_second_availability_zone_id

  tags = merge(local.tags, { Name = "ostrel-bench-rds-standby" })

  lifecycle {
    precondition {
      condition     = var.rds_second_availability_zone_id != var.availability_zone_id
      error_message = "rds_second_availability_zone_id must be another zone than availability_zone_id: RDS refuses a subnet group of one zone."
    }
  }
}

resource "aws_db_subnet_group" "bench" {
  count = var.rds_enabled ? 1 : 0

  name       = "ostrel-bench"
  subnet_ids = [aws_subnet.private.id, aws_subnet.rds_standby[0].id]

  tags = local.tags
}

# The durable defaults stay untouched: nothing here loosens synchronous_commit, fsync or full_page_writes. rds.force_ssl
# refuses every plaintext connection, and pg_stat_statements is preloaded for the readings the maintainer takes after a
# run (the remote rig itself reads none of the server).
resource "aws_db_parameter_group" "bench" {
  count = var.rds_enabled ? 1 : 0

  name   = "ostrel-bench"
  family = "postgres${split(".", var.postgres_engine_version)[0]}"

  parameter {
    name  = "rds.force_ssl"
    value = "1"
  }

  # A static parameter: it can only apply at a boot, and the instance is created with it.
  parameter {
    name         = "shared_preload_libraries"
    value        = "pg_stat_statements"
    apply_method = "pending-reboot"
  }

  tags = local.tags
}

resource "aws_db_instance" "bench" {
  count = var.rds_enabled ? 1 : 0

  identifier     = "ostrel-bench"
  engine         = "postgres"
  engine_version = var.postgres_engine_version
  instance_class = var.db_instance_class

  db_name  = local.rds_database
  username = local.admin_role
  password = random_password.role["admin"].result
  port     = 5432

  multi_az          = false
  availability_zone = data.aws_availability_zone.hot_path.name

  db_subnet_group_name   = aws_db_subnet_group.bench[0].name
  vpc_security_group_ids = [aws_security_group.postgres[0].id]
  publicly_accessible    = false

  parameter_group_name = aws_db_parameter_group.bench[0].name

  storage_type      = "gp3"
  allocated_storage = 50
  storage_encrypted = true

  # Short-lived, measured and destroyed: nothing of it is worth a backup or a final snapshot, and a change between
  # cells applies at once.
  backup_retention_period = 0
  skip_final_snapshot     = true
  apply_immediately       = true

  tags = local.tags
}
