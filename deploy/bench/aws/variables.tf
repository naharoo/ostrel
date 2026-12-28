# Inputs without a default are the ones the maintainer must supply: they name the account's people or hold secrets,
# and the repository holds neither. Everything with a default is a value that identifies no account.

variable "region" {
  description = "The region of the whole environment."
  type        = string
  default     = "us-east-1"
}

variable "availability_zone_id" {
  description = "The AZ ID of the one zone of the hot path (the bench host, the nodes and the cache). An ID, not a name: the same physical zone in every account."
  type        = string
  default     = "use1-az1"

  validation {
    condition     = can(regex("^[a-z]+[0-9]-az[0-9]+$", var.availability_zone_id))
    error_message = "availability_zone_id must be an AZ ID such as use1-az1, not a zone name such as us-east-1a."
  }
}

variable "vpc_cidr" {
  description = "The address range of the new VPC."
  type        = string
  default     = "10.42.0.0/16"
}

variable "node_arch" {
  description = "The architecture of the node hosts and tasks, one at a time: x86_64 (c7i.large) or arm64 (c7g.large)."
  type        = string
  default     = "x86_64"

  validation {
    condition     = contains(["x86_64", "arm64"], var.node_arch)
    error_message = "node_arch must be x86_64 or arm64."
  }
}

variable "ostrel_image_tag" {
  description = "The released tag of ghcr.io/naharoo/ostrel the nodes run, three numbers and nothing floating."
  type        = string
  default     = "0.1.0"

  validation {
    condition     = can(regex("^[0-9]+\\.[0-9]+\\.[0-9]+$", var.ostrel_image_tag))
    error_message = "ostrel_image_tag must be a released version such as 0.1.0: no latest, no v prefix, no partial version."
  }
}

variable "valkey_enabled" {
  description = "Whether the Backend is the ElastiCache for Valkey cache. Exactly one of valkey_enabled and rds_enabled is set: the nodes serve one Backend, and nothing is built (or paid for) that was not asked for."
  type        = bool
  default     = false
}

variable "rds_enabled" {
  description = "Whether the Backend is the RDS for PostgreSQL database. Exactly one of valkey_enabled and rds_enabled is set."
  type        = bool
  default     = false
}

variable "node_type" {
  description = "The ElastiCache node type of the Backend: cache.t4g.medium is the type the spec names, cache.m7g.large the comparison without bursting."
  type        = string
  default     = "cache.t4g.medium"

  validation {
    condition     = can(regex("^cache\\.[a-z0-9]+\\.[a-z0-9]+$", var.node_type))
    error_message = "node_type must be an ElastiCache node type such as cache.t4g.medium."
  }
}

variable "valkey_engine_version" {
  description = "The Valkey engine version."
  type        = string
  default     = "8.0"

  validation {
    condition     = can(regex("^8\\.", var.valkey_engine_version))
    error_message = "valkey_engine_version must be a Valkey 8.x version, which the parameter group's family names."
  }
}

variable "db_instance_class" {
  description = "The RDS instance class of the Backend: db.t4g.medium is the first cell the milestone names, db.m7g.large the comparison without bursting."
  type        = string
  default     = "db.t4g.medium"

  validation {
    condition     = can(regex("^db\\.[a-z0-9]+\\.[a-z0-9]+$", var.db_instance_class))
    error_message = "db_instance_class must be an RDS instance class such as db.t4g.medium."
  }
}

variable "postgres_engine_version" {
  description = "The PostgreSQL engine version: the newest major, whose number the parameter group's family carries."
  type        = string
  default     = "18"

  validation {
    condition     = can(regex("^18(\\.|$)", var.postgres_engine_version))
    error_message = "postgres_engine_version must be PostgreSQL 18, the newest major, which the parameter group's family names."
  }
}

variable "rds_second_availability_zone_id" {
  description = "The AZ ID of a second zone the RDS subnet group spans, because RDS refuses a subnet group of one zone even for a single-AZ instance. Nothing is placed in it; the database sits in the hot path's zone."
  type        = string
  default     = "use1-az2"

  validation {
    condition     = can(regex("^[a-z]+[0-9]-az[0-9]+$", var.rds_second_availability_zone_id))
    error_message = "rds_second_availability_zone_id must be an AZ ID such as use1-az2, not a zone name such as us-east-1b."
  }
}

variable "replica_count" {
  description = "The replicas of the cache's one primary."
  type        = number
  default     = 0

  validation {
    condition     = var.replica_count >= 0 && var.replica_count <= 5 && floor(var.replica_count) == var.replica_count
    error_message = "replica_count must be a whole number from 0 to 5."
  }
}

variable "valkey_shards" {
  description = "How many cache instances the Backend is made of: each is one shard of backend.redis.shards, a replication group of its own with the type, version and users of the first, and the nodes list them all. 1 is the Backend of the baseline, a single cache, and leaves every address as it is."
  type        = number
  default     = 1

  validation {
    condition     = var.valkey_shards >= 1 && var.valkey_shards <= 16 && floor(var.valkey_shards) == var.valkey_shards
    error_message = "valkey_shards must be a whole number from 1 to 16."
  }
}

variable "key_prefix" {
  description = "backend.redis.key_prefix of the nodes, which the users' rules are written over and the reset unlinks under."
  type        = string
  default     = "ostrel:"

  validation {
    condition     = can(regex("^[A-Za-z0-9_.-]+:$", var.key_prefix)) && !startswith(var.key_prefix, "bench-")
    error_message = "key_prefix must be one or more of letters, digits, underscore, dot and dash, ending in a colon, with no glob character and no space, and must not begin with bench-, the prefix of the harness's own keys."
  }
}

variable "max_connections" {
  description = "max_connections of each node's grpc listener: above the 20000 a node is to hold, with room for the Responders' and the harness's own."
  type        = number
  default     = 25000

  validation {
    condition     = var.max_connections >= 21000
    error_message = "max_connections must be at least 21000: 20000 held connections and the Responders' and the harness's own."
  }
}

variable "log_level" {
  description = "The log level of the nodes."
  type        = string
  default     = "info"

  validation {
    condition     = contains(["trace", "debug", "info", "warn", "error"], var.log_level)
    error_message = "log_level must be trace, debug, info, warn or error."
  }
}

variable "agent_trusted_role_arn" {
  description = "The ARN of the maintainer's SSO permission-set role, the one principal that may assume ostrel-bench-agent."
  type        = string

  validation {
    condition     = can(regex("^arn:aws:iam::[0-9]{12}:role/[A-Za-z0-9+=,.@_/-]+$", var.agent_trusted_role_arn))
    error_message = "agent_trusted_role_arn must be the ARN of one role: no wildcard and no account root."
  }
}

variable "signing_keys" {
  description = "The signing keys document every node reads (OSTREL_SIGNING_KEYS), written by `just bench-aws-secrets`."
  type        = string
  sensitive   = true
}

variable "client_secret" {
  description = "The plaintext secret of the benchmarks' client, which only the bench host reads."
  type        = string
  sensitive   = true
}

variable "client_secret_hash" {
  description = "The argon2id hash of client_secret, which the nodes' config carries."
  type        = string
}

variable "admin_client_secret" {
  description = "The plaintext secret of the bench-admin client of the control port, which only the bench host reads."
  type        = string
  sensitive   = true
}

variable "admin_client_secret_hash" {
  description = "The argon2id hash of admin_client_secret, which the nodes' config carries."
  type        = string
}
