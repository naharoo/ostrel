locals {
  project_tag = "ostrel-bench"
  tags        = { Project = local.project_tag }

  node_count = 3

  # The harness's own keys begin with this: the in-process benchmarks make a prefix of it for each run.
  harness_key_prefix = "bench-"

  # The keyspace the harness's in-process benchmarks are given on the shared Backend (`--key-prefix`): inside the
  # harness's own prefix, so that the bench-runner user may write it and the reset reclaims it, and delimited by the
  # colon the remote rig requires.
  harness_keyspace_prefix = "${local.harness_key_prefix}remote:"

  node_ports = {
    data    = 7700
    http    = 7710
    control = 7790
    ops     = 9090
  }

  architectures = {
    x86_64 = {
      instance_type   = "c7i.large"
      ami_parameter   = "/aws/service/ecs/optimized-ami/amazon-linux-2023/recommended/image_id"
      task_cpu_family = "X86_64"
    }
    arm64 = {
      instance_type   = "c7g.large"
      ami_parameter   = "/aws/service/ecs/optimized-ami/amazon-linux-2023/arm64/recommended/image_id"
      task_cpu_family = "ARM64"
    }
  }
  architecture = local.architectures[var.node_arch]

  image = "ghcr.io/naharoo/ostrel:${var.ostrel_image_tag}"

  # A small public image pinned by digest: it only writes the config file the node reads, because the node's image has
  # no shell and `serve` takes its config from a file alone.
  init_image = "docker.io/library/busybox@sha256:5b0da975d434fb4475a57a353c505122dffbe8b066b7414a3a4391e20bc41028"

  names = {
    cluster   = "ostrel-bench"
    service   = "ostrel-bench-nodes"
    namespace = "ostrel-bench.internal"
  }

  # The prefixes the reset unlinks under, in this order: the nodes' own and the harness's own.
  unlink_prefixes = [var.key_prefix, local.harness_key_prefix]

  # What the node config's backend section is, chosen by the one enabled Backend (the node task definition refuses a
  # plan that enables both or neither).
  backend_kind = var.rds_enabled ? "postgres" : "redis"

  # The Postgres names, mirroring the Valkey prefixes: the serving role owns the nodes' schema, the harness's
  # in-process benchmarks create schemas under their own prefix, and the reset drops both families.
  node_schema           = "ostrel"
  node_role             = "ostrel_node"
  runner_role           = "bench_runner"
  admin_role            = "ostrel_admin"
  rds_database          = "ostrel"
  harness_schema_family = "bench_"
  # The keyspace analog on Postgres (`--schema-prefix`): under the harness's own family, so the reset reclaims it, and
  # ending in the underscore the remote rig requires.
  harness_schema_prefix = "${local.harness_schema_family}remote_"
  drop_schema_prefixes  = [local.node_schema, local.harness_schema_family]
}
