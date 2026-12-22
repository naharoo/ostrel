# 1214. The bench environment is one flat project of three hosts and an init container, and it fills the places the decisions left open with the local rig's own values

- Status: Accepted
- Date: 2026-12-22

## Context

Decisions 16 to 34 of the milestone fix the shape of the bench environment (a VPC in one zone chosen by its ID, three ECS-on-EC2 hosts, ElastiCache for Valkey, a bench host, Cloud Map, roles, local encrypted state) and leave a number of choices to the implementation. This records each one that had to be interpreted, so that a reader of the project does not have to rediscover why.

## Decision

- **One flat root module** in `deploy/bench/aws/`, one `.tf` file for each concern, no child modules: it is applied once by one person and destroyed, and a module boundary would only be a place for a test to need an address that crosses it.
- **The zone is an ID, and its name is derived.** The subnets set `availability_zone_id` and never `availability_zone` (a test reads the file for it). ElastiCache's `preferred_cache_cluster_azs` takes names, so it gets the name `data.aws_availability_zone` resolves from the ID. The default is `use1-az1`; whether the four instance types and the two cache types are offered in a given zone is the maintainer's to read from the account, and the variable moves the zone.
- **Hosts are three `aws_instance`, not an Auto Scaling group**: the milestone wants three known hosts, one task on each, and an ASG adds a capacity provider and a scaling policy to switch off. Each registers itself with `ECS_CLUSTER` in its user data. The ECS-optimised Amazon Linux 2023 AMI and the bench host's Amazon Linux 2023 AMI are read from the public SSM parameters AWS publishes, so the project holds no AMI owner and no AMI id.
- **Managed policies are looked up by name** (`AmazonEC2ContainerServiceforEC2Role`, `AmazonSSMManagedInstanceCore`), so no ARN is written in the project. Every other policy is written out, and the agent's is the exact set of actions the milestone lists, which a test compares as a set.
- **A newer AMI replaces no host.** The AMI parameters name the image current today; `ignore_changes = [ami]` on the node hosts and the bench host keeps a later apply from replacing a host under a running benchmark. The bench host's cloud-init and scripts do replace it (`user_data_replace_on_change`), on purpose: cloud-init runs once, and a host that kept its first boot would run scripts that are not the repository's. Results are pulled before an apply that changes them.
- **The tasks cannot reach the hosts' role.** The hosts' instance metadata answers one hop, and the ECS agent of a node host is told `ECS_AWSVPC_BLOCK_IMDS=true`, so a task's containers do not take the container-instance role.
- **The agent and the host may change what the service runs.** `ecs:UpdateService` is scoped to the service's ARN and not to what it sets (the task definition, the network configuration); a condition key for that is not one this stage could confirm without an account, so it is not written, and the agent's trust is the whole permission set of the role, which the maintainer's grant of the role to the agent already is. The trust names a role, not a session: the role's unique id changes if it is recreated, and the trust must be applied again then.
- **The service is created at zero and ignores its desired count.** `node_task_count` (3) is an output, which `just bench-aws-up` and the host's environment (`BENCH_NODE_DESIRED_COUNT`) carry to the scripts. The service replaces tasks in place (`deployment_minimum_healthy_percent` 0, maximum 100), because with one task to a host there is no free host to start a task on first.
- **The migrate task is a second task definition** of the same containers with a different command and a small size, never a service: the agent's `ecs:RunTask` is allowed on its family only.
- **The init container is `busybox` from Docker Hub, pinned by the digest of its multi-architecture index.** The milestone asks for a small public image by digest; this one has a shell, runs on both architectures, and is pulled from Docker Hub through the NAT, beside the node image from ghcr.io; three anonymous pulls from one address are far inside Docker Hub's limit. The config is passed in an environment variable and written with `printf '%s'`, so a `$` in an argon2id hash is never expanded.
- **The deployed config takes the local rig's values where the benchmarks need one**: the claim poll (250 ms), the Responders' heartbeat and lease (5 minutes and 3 hours, which put no heartbeat in a run), the retry policy of the `retry` benchmark (two attempts, 500 ms apart, no jitter, one redelivery, no different-Responder preference) and the op timeout of `connections` (one hour). The local rig applies the last two to one benchmark each; a deployed cluster has one config, so they apply to every op, which changes a benchmark only where a call fails or is held, and the record states it. Nothing else of the local timing is set, so the rest are the config's defaults; the Backend's command timeout is the default (2 s), not the local rig's, because the network is real.
- **Limits:** the grpc listener allows 25 000 connections (`max_connections`, at least 21 000), the token endpoint 1 000 a second with a burst of 2 000 (inside the spec's bounds), and the control issuer is the cluster's own, read at the node's own loopback port.
- **Secrets are read by name, not by ARN, on the bench host**: the host's environment file holds `ostrel-bench/<purpose>` and no account-bearing string, and the policies name the ARNs. The bench host's role may read four of the six secrets.
- **Tags**: every resource that takes tags has `tags = local.tags` (or a merge with a `Name`), and a test lists them, because the provider's `default_tags` do not show in the configuration a test can read.
- **The default network range is `10.42.0.0/16`**, private and identifying nothing; the variable moves it.
- **The ACL of the disabled `default` user is `off +get ~keys*`**, the string AWS's own documentation uses to disable it, so that ElastiCache accepts it.
- **State encryption** is `encryption.tf` with `enforced = true` for state and plan, a `pbkdf2` key provider named `state` whose passphrase only `TF_ENCRYPTION` supplies. A `tofu` run without it fails, which is the point.

## Consequences

The first apply is the first time the ACL strings, the zone's instance offerings, the init image's pull through the NAT and the TLS roots of the distroless image meet AWS; each is a risk the milestone already names, and a difference is recorded when it is found. Nothing here was applied. What `tofu test` cannot show is listed in the README as unverified until the first apply.

## Alternatives considered

- An Auto Scaling group with a capacity provider: more moving parts for a count that never changes.
- A module for each concern: indirection with a single caller.
- A config template with the local rig's timing in full: values that exist to take a laptop's stalls out of a test are not an operating point for a cluster on a network.
