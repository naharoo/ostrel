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
| `bench-runner` | the same rule over `bench-*` (the in-process benchmarks' own keys) and `INFO`, without `SCRIPT FLUSH`, `SCRIPT KILL` and the `FUNCTION` commands | the harness: `eval "$(bench-env)"` on the bench host sets `OSTREL_BENCH_RUNNER_URL`, which is `--backend-url-env` |
| `bench-admin` | `INFO`, `SCAN`, `UNLINK` under the key prefix and `bench-*`, and the connection commands that are not dangerous (no `CLIENT KILL`) | the reset script only |
| `default` | nothing: it is switched off | |

## The reset

The remote rig's reset command is `/usr/local/bin/bench-cluster reset` on the bench host. It reads the service's tasks, takes the service to zero, and waits for each of those tasks to stop, unlinks every key under each prefix of `BENCH_UNLINK_PREFIXES` (the nodes' prefix, then `bench-`) and no key outside them, runs the migrate task and requires its exit code to be 0, and brings the service back to three tasks. Any failure ends it with status 1, and nothing after it runs. **Every node has a new address afterwards**: the rig must resolve `BENCH_NODES_NAME` again, which it does after each reset.

## Check

`just bench-aws-check` runs the pinned OpenTofu (downloaded and verified, under the target directory) over a copy of this directory's `.tf`, `.tftpl`, `.tftest.hcl`, `.sh` and `.yaml` files (no tfvars, state or note): `fmt -check`, `validate`, `test` with mocked providers (it fails unless exactly the expected number of runs passed), the plan that is given nothing, the three shell tests, and `ostrel config check` over the config tofu renders. It needs a Rust toolchain for the last step. It needs the network (GitHub releases, the OpenTofu registry) and no AWS credential, and it is part of `just ready`.

## Sync and replacement

`just bench-aws-sync` sends the files git tracks and a revision file, and nothing else; a file deleted from git stays on the host until it is removed there. A change to the bench host's cloud-init or scripts replaces the host at the next apply (`user_data_replace_on_change`), so pull the results first (`just bench-aws-pull`); a newer AMI replaces no host. `just bench-aws-ssh` refuses a key at `BENCH_SSH_KEY` that it did not make.

## Trust

The agent role's trust names the role of `agent_trusted_role_arn` and nothing wider, and the permission set behind it is trusted as a whole: `ecs:UpdateService` is scoped to the service, not to what it sets. The trust holds the role's unique id, so recreating that role means applying again.

## Unverified until the first apply

`tofu test` runs over mocked providers, so these meet AWS only at the maintainer's first apply, and a difference is recorded then:

- the exact ACL strings of the three users (ElastiCache accepting `+@connection -@dangerous` before `+info`, `-script|flush`, `-script|kill` and `-function`, and the `&P*` channel patterns and `+config|get`), and that `CLIENT KILL` is among the dangerous commands there;
- the ECS agent working with a one-hop instance metadata service and `ECS_AWSVPC_BLOCK_IMDS=true`, and tasks not reaching the host role;
- the `ssm:ResumeSession` resource pattern;
- the zone's offerings, the init image's pull through the NAT and the TLS roots of the node image.
