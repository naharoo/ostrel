# The bench environment

An OpenTofu project that builds what the remote rig of `ostrel-bench` measures: three Ostrel nodes (ECS on EC2, one task on each of three dedicated hosts), an ElastiCache for Valkey Backend across a real network, and a bench host that drives them. It is short-lived: apply, measure, destroy, within hours. **Only the maintainer applies or destroys it.** Nothing in this directory names an account, a profile, an address, an ARN or a secret.

This file holds what stage 3 of M11a fixed. The full runbook (from `just bench-aws-secrets` to `just bench-aws-down`, with the CI step) is stage 4's and extends it.

## What is in it

| File | What it builds |
|---|---|
| `versions.tf`, `encryption.tf` | OpenTofu and the two providers pinned exactly; state encryption, enforced, its passphrase from `TF_ENCRYPTION` |
| `network.tf`, `security.tf` | the VPC, one private and one public subnet in the zone named by its ID, one NAT gateway, the endpoints, and security groups whose every ingress rule names a group |
| `valkey.tf`, `secrets.tf` | the cache, its parameter group (`noeviction`), its users, and the six secrets |
| `ecs.tf` | the cluster, the three hosts, the node and migrate task definitions, the service (created at zero tasks), Cloud Map |
| `bench_host.tf`, `cloud-init/` | the bench host, its limits and toolchain, the scripts and the environment they read |
| `iam.tf` | the task execution role, the hosts' roles, and `ostrel-bench-agent` |
| `config/ostrel.yaml.tftpl` | the config every node reads, written into the task by an init container |
| `scripts/` | `bench-cluster.sh` (stop, unlink, migrate, start, reset, up), `bench-env.sh`, `bench-aws.sh` (the `just bench-aws-*` recipes) |
| `tests/`, `tests_missing/` | `tofu test` over mocked providers |

## Inputs

`terraform.tfvars.example` names every input. Six have no default and must be supplied: `agent_trusted_role_arn` (your SSO permission-set role's ARN; the trust policy names it and nothing wider) in `terraform.tfvars`, and the five secrets of `secrets.auto.tfvars`, which `just bench-aws-secrets` writes. The defaults identify no account: region `us-east-1`, zone ID `use1-az1`, image tag `0.1.0`, `node_arch` `x86_64`, cache `cache.t4g.medium` with no replica, key prefix `ostrel:`.

The state is local and encrypted; set `TF_ENCRYPTION` before any `tofu` command, for example in the gitignored `.envrc` of this directory:

    export TF_ENCRYPTION='key_provider "pbkdf2" "state" { passphrase = "<a long passphrase of your own>" }'

## The Backend's users

| User | May | Held by |
|---|---|---|
| `ostrel-node` | the operations guide's rule over the key prefix | the nodes |
| `bench-runner` | the same rule over `bench-*` (the in-process benchmarks' own keys) and `INFO` | the harness: `eval "$(bench-env)"` on the bench host sets `OSTREL_BENCH_RUNNER_URL`, which is `--backend-url-env` |
| `bench-admin` | `INFO`, `SCAN`, `UNLINK` under the key prefix and `bench-*` | the reset script only |
| `default` | nothing: it is switched off | |

## The reset

The remote rig's reset command is `/usr/local/bin/bench-cluster reset` on the bench host. It takes the service to zero tasks and checks none is left, unlinks every key under each prefix of `BENCH_UNLINK_PREFIXES` (the nodes' prefix, then `bench-`) and no key outside them, runs the migrate task and requires its exit code to be 0, and brings the service back to three tasks. Any failure ends it with status 1, and nothing after it runs. **Every node has a new address afterwards**: the rig must resolve `BENCH_NODES_NAME` again, which it does after each reset.

## Check

`just bench-aws-check` runs the pinned OpenTofu (downloaded and verified, under the target directory) over a copy of this directory: `fmt -check`, `validate`, `test` with mocked providers, the plan that is given nothing, and the reset script's test. It needs the network (GitHub releases, the OpenTofu registry) and no AWS credential, and it is part of `just ready`.
