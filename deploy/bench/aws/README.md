# The bench environment

An OpenTofu project that builds what the remote rig of `ostrel-bench` measures: three Ostrel nodes (ECS on EC2, one task on each of three dedicated hosts), one Backend across a real network — an ElastiCache for Valkey cache or an RDS for PostgreSQL database, exactly one per plan, chosen by `valkey_enabled` or `rds_enabled` ([ADR 1325](../../../docs/adr/1325-the-bench-environment-builds-exactly-one-backend-chosen-by-a-variable-and-none-by-default.md)) — and a bench host that drives them. It is short-lived: apply, measure, destroy, within hours. **Only the maintainer applies or destroys it.** Nothing in this directory names an account, a profile, an address, an ARN or a secret.

This file is the runbook: it takes a reader from `just bench-aws-secrets` to `just bench-aws-down`, and below it are the reference sections of what the project builds. Everything the repository can check without an account is checked by `just ready` and CI; what only an account can show is listed under [Unverified until the first apply](#unverified-until-the-first-apply).

## Who does what

| Step | Role | Why |
|---|---|---|
| 1 to 4: prerequisites, secrets, variables, `just bench-aws-up` | **the maintainer** | they create, change and pay for AWS resources |
| 5: the SSH config for the bench host | **the maintainer** (or the agent, if it is given the state passphrase) | it reads the state, which holds the Backend's passwords; run again whenever `up` regenerated the config and key, which makes the agent's copies stale |
| 6 to 9: sync, build, run a cell, pull, fetch the CloudWatch figures and node logs, check | **the agent role** (a session under `ostrel-bench-agent`) | the role may reach the bench host and read metrics and logs, and nothing that changes the environment |
| 10: the record | the agent writes it; the maintainer reviews and merges it | |
| 11: between cells (`terraform.tfvars`, `just bench-aws-up`) and 12: `just bench-aws-down` | **the maintainer** | an agent never applies or destroys |

## 1. Prerequisites

On the maintainer's machine:

- **OpenTofu 1.13.12 exactly** (`required_version` is `= 1.13.12`). `just bench-aws-check` downloads that release, checks its SHA-256 and keeps it under the target directory (`target/opentofu-1.13.12/tofu` unless `CARGO_TARGET_DIR` says otherwise); put that directory on `PATH` or install the same release yourself. The scripts call `tofu` from `PATH`.
- The **AWS CLI v2** and the **`session-manager-plugin`**, for the SSH tunnel; `ssh`, `ssh-keygen`, `rsync`, `git`, `python3`, `openssl`, `just`, and **Docker** (`just bench-aws-secrets` runs the released image).
- An **SSO profile** for the account the environment goes to, made in `~/.aws/config`, and a **second profile chained to `ostrel-bench-agent`** (`role_arn` is the role's ARN, which exists only after the first apply; `source_profile` is the SSO profile). Neither profile belongs in the repository. A chained profile's session lasts one hour at most, which is why the long run of step 7 starts on the host and survives it.
- **The state passphrase**, in the environment of every shell that runs `tofu` or a `just bench-aws-*` recipe that reads the state, for example in the gitignored `.envrc` of this directory (see [Inputs](#inputs)).

On the agent's machine: the AWS CLI v2, the `session-manager-plugin`, `ssh`, `rsync`, `just` and `git`, the chained profile as `AWS_PROFILE`, and the SSH config and key of step 5. It needs no state and no passphrase.

Optionally, a local pre-commit hook that runs `just account-guard` keeps an account detail out of a commit; it stays outside the repository's hooks.

## 2. The secrets (maintainer)

```sh
just bench-aws-check                      # also fetches the pinned tofu, if this machine has not
export PATH="$PWD/target/opentofu-1.13.12:$PATH"
just bench-aws-secrets 0.1.0              # the released image's tag; changes nothing in AWS
```

This draws the client secrets and the signing keys here and writes the gitignored, mode 600 `secrets.auto.tfvars`. It refuses to overwrite an existing one, because drawing again under a live environment would change what the nodes hold.

## 3. The variables (maintainer)

```sh
cp deploy/bench/aws/terraform.tfvars.example deploy/bench/aws/terraform.tfvars
```

Fill in `agent_trusted_role_arn` (your SSO permission-set role), choose the Backend of the cell about to run — exactly one of `valkey_enabled = true` or `rds_enabled = true`; a plan with both or neither is refused — and set `node_arch` and the Backend's size. The Valkey cells of the matrix:

| Cell | `node_arch` | `node_type` |
|---|---|---|
| 1 | `x86_64` | `cache.t4g.medium` |
| 2 | `x86_64` | `cache.m7g.large` |
| 3 | `arm64` | `cache.t4g.medium` |
| 4 | `arm64` | `cache.m7g.large` |

and the RDS cells (`rds_enabled = true`, on `x86_64` unless the record says otherwise):

| Cell | `db_instance_class` |
|---|---|
| 5 | `db.t4g.medium` |
| 6 | `db.m7g.large` |

The order 1, 2, 4, 3 changes one variable between cells (step 11); switching between a Valkey and an RDS cell replaces the Backend and the bench host (its environment changes), so pull first. `ostrel_image_tag` defaults to `0.1.0`; set it to the release to measure and give `just bench-aws-secrets` the same tag. The record names the tag and every other variable that was set.

## 4. Apply (maintainer)

```sh
export AWS_PROFILE=<your SSO profile>
aws sso login
tofu -chdir=deploy/bench/aws init
tofu -chdir=deploy/bench/aws plan         # read it: this is the first time the project meets a real account
just bench-aws-up                         # tofu apply (it asks), the migrate task, then the service's three tasks
```

`init` writes `.terraform/` and `.terraform.lock.hcl` here; both are gitignored and stay on this machine. The apply takes as long as the Backend takes to create (ten minutes or more for a cache or a database, an estimate), and the bench host's cloud-init needs a few minutes more for its toolchain. `just bench-aws-up` ends when the service is stable at three tasks; on an RDS cell it first waits for the bench host's cloud-init and runs `bench-cluster bootstrap` over SSH there — the serving and runner roles, their grants and the nodes' schema; only the host's subnet reaches the database ([ADR 1326](../../../docs/adr/1326-the-bench-host-bootstraps-the-postgres-roles-and-the-reset-drops-schemas-by-prefix-and-recreates-the-nodes-schema.md)) — before the migrate task, writing the SSH config of step 5 if it is not already there — or not current: a config whose `HostName` is not the instance the state names points at a host an apply replaced, and is regenerated along with its ephemeral key — step 5 is then run again: the agent's copies from before are stale, and it needs the new config and key. If the apply fails, the first suspect is an item of [Unverified until the first apply](#unverified-until-the-first-apply): record what AWS said, change nothing quietly, and tell whoever maintains the repository.

The agent's chained profile needs the role's ARN, which this prints:

```sh
aws iam get-role --role-name "$(tofu -chdir=deploy/bench/aws output -raw agent_role_name)" --query Role.Arn --output text
```

## 5. The SSH config (maintainer)

```sh
just bench-aws-ssh
```

writes the gitignored `deploy/bench/aws/ssh_config` and an ephemeral key at `~/.ssh/ostrel-bench-ephemeral` (`BENCH_SSH_KEY` moves it; the script refuses a key it did not make). It reads the instance id from the state, which is why the maintainer runs it: give the agent the config and the key, and the agent never holds the passphrase. At each connection the config's `ProxyCommand` pushes the public key to the host through EC2 Instance Connect (valid for 60 seconds) and opens a Session Manager session, under the `AWS_PROFILE` of the connecting shell, so the agent connects under its chained profile. An agent that has the passphrase runs the recipe itself.

## 6. Sync and build (agent)

```sh
export AWS_PROFILE=<the chained profile>
just bench-aws-sync                       # the files git tracks and .bench-revision, over the tunnel, into ~/ostrel on the host
ssh -F deploy/bench/aws/ssh_config ostrel-bench 'cloud-init status --wait; test -f /var/lib/ostrel-bench/ready && echo ready'
ssh -F deploy/bench/aws/ssh_config ostrel-bench
```

Once the host prints `ready`, on the host:

```sh
cd ~/ostrel && . ~/.cargo/env
cargo build --release --locked -p ostrel-bench
cargo build --release --locked -p ostrel-e2e --bin ostrel-e2e-responder
ulimit -n                                 # 1048576; the 60 000 held connections of `connections` need it
cat .bench-revision                       # the commit, and "dirty files: 0": a record is made from a clean tree
```

The first build compiles the workspace's dependencies and takes a while (not measured). The harness finds the Responder binary beside itself, in `target/release`. After any change, sync and build again; a file deleted from git stays on the host until it is removed there.

## 7. Run a cell (agent)

On the host, write the script once:

```sh
cat > ~/run-cell.sh <<'EOF'
#!/usr/bin/env bash
# usage: run-cell.sh <label>; the environment of the shell that starts it holds the harness's inputs
set -u
cell=$1
out=$HOME/bench-results
mkdir -p "$out"
cp "$HOME/ostrel/.bench-revision" "$out/$cell.revision"
if [ "$BENCH_BACKEND" = postgres ]; then
  keyspace="--backend postgres --schema-prefix $BENCH_HARNESS_SCHEMA_PREFIX"
else
  keyspace="--key-prefix $BENCH_HARNESS_KEY_PREFIX"
fi
for responders in 1 4; do
  name=$out/$cell-responders$responders
  date -u +%s > "$name.start"
  "$BENCH_HARNESS" remote \
    --nodes-name "$BENCH_NODES_NAME" --data-port 7700 --http-port 7710 --control-port 7790 --ops-port 9090 \
    --client-id bench --client-secret-env OSTREL_BENCH_CLIENT_SECRET \
    --admin-id bench-admin --admin-secret-env OSTREL_BENCH_ADMIN_CLIENT_SECRET \
    --backend-url-env OSTREL_BENCH_RUNNER_URL $keyspace \
    --reset-command "/usr/local/bin/bench-cluster reset" \
    --runs 5 --responders "$responders" --connections 20000 > "$name.txt" 2>&1
  echo $? > "$name.exit"
  date -u +%s > "$name.end"
done
EOF
```

Then start it, with the inputs in the environment of that shell only:

```sh
eval "$(bench-env)"                             # OSTREL_BENCH_RUNNER_URL, OSTREL_BENCH_CLIENT_SECRET, OSTREL_BENCH_ADMIN_CLIENT_SECRET
set -a; . /etc/ostrel-bench/bench.env; set +a   # BENCH_NODES_NAME, BENCH_HARNESS_KEY_PREFIX, BENCH_HARNESS and the rest, none a secret
mkdir -p ~/bench-results
nohup bash ~/run-cell.sh cell1 > ~/bench-results/cell1.nohup 2>&1 &
```

For each of `--responders 1` and `--responders 4` it runs the default set of the remote rig (`unary`, `watch`, `retry`, `claim`, `branches`, `waiters`, `herd`, `connections`, `streams`) with `--runs 5`, and `connections` at 20 000 held connections on each node, 60 000 from the host (it measures once, whatever `--runs` says). The reset (`bench-cluster reset`: the service to zero tasks, the Backend cleared — keys unlinked on Valkey, the prefixed schemas dropped and the nodes' schema recreated on Postgres — migrate, three tasks) runs before each benchmark, about a minute each, and the nodes have new addresses after it, which the rig resolves again. `storm` and `http` run only when named: `--only storm --only http` in one more invocation adds them. The harness refuses `decomposition`, `slow-backend`, `revision-sweep` and `stream-window`, each with its reason; on Postgres it also refuses `--postgres-route`, `--postgres-synchronous-commit` and `--backend all`, since it starts no server.

**What an RDS row can claim** ([ADR 1324](../../../docs/adr/1324-the-bench-rig-labels-each-postgres-row-by-what-it-measured-and-tells-the-poll-of-a-pooled-one.md)): the remote rig reads none of the server — no statistics, no `pg_stat_statements`, no CPU — so a Postgres row of this environment carries only what the harness measured from outside, is labelled `postgres` whatever the far side's pooling or durability (the rig cannot check either; this environment deploys no pooler and keeps the durable defaults, and the record may say so as a fact about the deployment, not the row), and has no `valkey over` counterpart. The server-side figures come from CloudWatch alone (step 8).

Follow a run with `tail ~/bench-results/cell1-responders1.txt`. The `*.exit` files hold each invocation's exit status: **a non-zero status or a missing file means the cell is not complete.** A cell takes hours (an estimate; none has been run). The run is a process of the host, not of the tunnel, so the agent's session may end while it goes on.

## 8. Pull, and fetch the CloudWatch figures and node logs (agent)

Back on the agent's machine, for each invocation once it has ended (`*.start` and `*.end` are epoch seconds):

```sh
just bench-aws-pull                       # ~/bench-results on the host into bench-results/, which git ignores
cell=cell1; responders=1; region=us-east-1
prefix=bench-results/$cell-responders$responders
start=$(cat $prefix.start); end=$(cat $prefix.end)

aws cloudwatch get-metric-statistics --region $region --namespace AWS/ElastiCache \
  --metric-name EngineCPUUtilization --dimensions Name=CacheClusterId,Value=ostrel-bench-001 \
  --start-time $start --end-time $end --period 60 --statistics Average Maximum \
  > $prefix.engine-cpu.json

# the t4g cells only
aws cloudwatch get-metric-statistics --region $region --namespace AWS/ElastiCache \
  --metric-name CPUCreditBalance --dimensions Name=CacheClusterId,Value=ostrel-bench-001 \
  --start-time $start --end-time $end --period 60 --statistics Minimum Maximum \
  > $prefix.cpu-credit-balance.json

aws logs filter-log-events --region $region --log-group-name /ostrel-bench \
  --start-time $((start * 1000)) --end-time $((end * 1000)) \
  --filter-pattern '{ $.level = "WARN" || $.level = "ERROR" }' --query 'events[].message' --output json \
  > $prefix.node-warnings.json
```

On an RDS cell the cache metrics above do not exist; take the database's instead (the namespace is `AWS/RDS`, the dimension the instance identifier), and `CPUCreditBalance` for `db.t4g` only:

```sh
aws cloudwatch get-metric-statistics --region $region --namespace AWS/RDS \
  --metric-name CPUUtilization --dimensions Name=DBInstanceIdentifier,Value=ostrel-bench \
  --start-time $start --end-time $end --period 60 --statistics Average Maximum \
  > $prefix.db-cpu.json
```

Once per cell, what the record names about the cache:

```sh
aws elasticache describe-cache-clusters --region $region --cache-cluster-id ostrel-bench-001 \
  --query 'CacheClusters[0].[Engine,EngineVersion,CacheNodeType]' --output text
```

or about the database:

```sh
aws rds describe-db-instances --region $region --db-instance-identifier ostrel-bench \
  --query 'DBInstances[0].[Engine,EngineVersion,DBInstanceClass]' --output text
```

`ostrel-bench-001` is the cache's one primary (`ostrel-bench` is the replication group; its first member is that with `-001`). The window of each figure is the whole invocation, because the harness prints no time for each run; the `valkey over <row>` lines of its own output give Valkey's CPU for each row exactly. For a CloudWatch figure of one benchmark alone, run that benchmark by itself (`--only <name>`) in an invocation of its own. ElastiCache's CloudWatch metrics have one-minute resolution, so a figure is a minute's statistic. The node-warnings file is `[]` when no node warned or erred; the record says which it was, so that no run is recorded as clean while a node warned or refused. Two warnings per node are expected at every startup and mean nothing, and which two depends on the cell's Backend. On a Valkey cell: the node cannot verify `noeviction` because ElastiCache refuses `CONFIG GET maxmemory-policy` (the parameter group sets it), and the one-shot jwks warmup retry — and never a TLS warning. On an RDS cell: the adapter's one `insecure_skip_verify` warning ([ADR 1327](../../../docs/adr/1327-tls-to-the-rds-is-forced-by-the-server-the-host-verifies-through-the-region-truststore-and-the-nodes-encrypt-unverified.md)), and the same jwks warmup retry — and never `noeviction`. **Write the node-warnings file before the teardown**: the log group goes down with the environment, and the first measurement lost two cells' archives that way. An unattended watcher that reads AWS goes blind when the SSO session behind the profile expires; make it say "blind since …" rather than loop silently, and `aws sso login` restores it (the benchmark itself runs on the host and is unaffected). The agent's role may read the environment's log group, the cache (`elasticache:DescribeReplicationGroups` and `elasticache:DescribeCacheClusters`), the database (`rds:DescribeDBInstances`) and CloudWatch metrics — beyond those reads it holds only what the SSH session and the cluster's reset need ([iam.tf](iam.tf)), and nothing else of the account.

## 9. Check what was pulled (agent)

Before writing the record: every `*.exit` holds `0`; every `.revision` says `dirty files: 0`; each output file holds a row for every benchmark of the set; the node-warnings files are what you expected; and no row was run over a saturated host. The harness does not measure the host's CPU: watch `top` or `vmstat 5` on the host during a row if in doubt, and say in the record what you saw.

## 10. The record (agent)

`docs/benchmarks/aws-<date>.md`, in the format of the earlier records ([`m8.md`](../../../docs/benchmarks/m8.md) is one): a title, `## The method`, the tables of results, what they say, and `## Not measured`. The milestone requires of it:

- **The method**: the instance types of the nodes, the bench host and the cache, the image tag, the Valkey engine version, the region and the AZ ID, the architecture of every cell, the commit the harness was built from, `--runs 5`, the Responder counts, and that **the runs of a benchmark share a cluster** (the reset runs before each benchmark, not before each run, unlike on the local rig).
- **Every cell's rows**: the total, the total divided by three where the harness tells it (`unary` only: `http`, `streams` and `retry` go through the first node alone and are not divided, and the record says so), the percentiles, Valkey's CPU as the `valkey over <row>` lines give it; the `connections` count against each node's own, disagreements included; CloudWatch `EngineCPUUtilization`, and for t4g `CPUCreditBalance` at the start and the end; and the nodes' warnings and errors.
- **Which component saturated first** (three nodes share one Valkey thread), the cross-architecture comparison, and **each target met or missed**, with its condition ([ADR 0028](../../../docs/adr/0028-performance-targets.md) sets the targets).
- **The "Not measured" gaps** of the earlier records that this closes, and the ones it does not.
- Nothing that identifies the account: no account number, ARN, profile name, address or key name. The harness prints addresses in places; strip them. Run `just account-guard` and `just links` before committing.

The record goes on a branch of its own with its own PR, which the maintainer merges.

## 11. Between cells (maintainer)

The agent pulls the finished cell first (`just bench-aws-pull`): replaced node hosts, and a cache that is replaced, lose what they held. Then change `node_arch` or `node_type` in `terraform.tfvars` (the order 1, 2, 4, 3 changes one at a time) and run `just bench-aws-up` again: it applies, runs the migrate task and sets the service to three. Changing `node_arch` replaces the three node hosts; changing `node_type` modifies the cache in place **upward only**: the first measurement scaled `cache.t4g.medium` to `cache.m7g.large` in place (users and endpoint intact), and ElastiCache refused the reverse one second in — **while `tofu apply` exited 0**. Never trust a zero exit as "the type changed": after every `node_type` apply, read the type back (`aws elasticache describe-replication-groups --replication-group-id ostrel-bench --query 'ReplicationGroups[0].CacheNodeType'`). When the in-place change is refused, `tofu apply -replace='aws_elasticache_replication_group.bench[0]'` (the counted address: the cache is optional now) recreates the cache at the target type with the same id and endpoint, touching no host — lighter than the full fallback of `just bench-aws-down` and a fresh `just bench-aws-up`, which remains the last resort, with `secrets.auto.tfvars` left as it is. A replaced cache is empty: the migrate and the service restart of `just bench-aws-up` must follow. Neither variable replaces the bench host, so its build, `~/run-cell.sh` and the SSH config stay. Between the two RDS cells, `db_instance_class` is written to modify the instance in place (`apply_immediately`), but no apply has shown it: read the class back afterwards (`aws rds describe-db-instances --db-instance-identifier ostrel-bench --query 'DBInstances[0].DBInstanceClass'`), as the cache taught with `node_type`. Switching Backend kinds replaces the bench host (its environment is part of its cloud-init), so pull first.

### The shard sweep (maintainer, then agent)

The sweep of M14-4 measures the Backend made of 1, 2 and 4 cache instances at one cache type, with `valkey_enabled = true`. `valkey_shards` in `terraform.tfvars` is the count: each instance after the first is a replication group of its own (`ostrel-bench-1`, `ostrel-bench-2`, …) of the first's type, engine version, parameters, users, subnets and security group, and the node config lists them in order under `backend.redis.shards`, the first by `OSTREL_REDIS_URL` and each further one by `OSTREL_REDIS_URL_<position>`, which the node task fills from a secret of its own (`node_shard_url_<position>`). The reset reads the bench-admin URL of each further shard from a secret of its own as well (`bench_admin_shard_url_<position>`, listed to the bench host in `BENCH_ADMIN_SHARD_URL_SECRETS`). The first keeps its address, so raising the count plans additions alone.

1. Pull the finished cell first (`just bench-aws-pull`).
2. Set `valkey_shards` to the next count and run `just bench-aws-up`. It applies, migrates and sets the service to three; the migrate task opens every shard.
3. Read the instances back: `aws elasticache describe-replication-groups --query 'ReplicationGroups[?starts_with(ReplicationGroupId, `ostrel-bench`)].[ReplicationGroupId,CacheNodeType,Status]'` must list `valkey_shards` groups of the one type.
4. Run the cell as in section 7. The reset clears every shard (section 11). The harness reaches the first shard alone with its `BENCH_*` users; its readings of the Backend (the command counters, the `INFO` sections) are the first shard's, so the record takes the cache's load per shard from CloudWatch, one series per replication group, and the node's from the harness.
5. Lowering the count destroys the instances above it with the data they hold: pull first, and reset the keyspace (section 11) after, since the slots of the removed shards are gone with them.

Change `valkey_shards` between cells one step at a time (1, 2, 4), and `node_type` only upward, as above.

## 12. Teardown (maintainer)

```sh
just bench-aws-pull                       # first: the host's disk goes with it
just bench-aws-down                       # tofu destroy (it asks)
aws resourcegroupstaggingapi get-resources --region us-east-1 --tag-filters Key=Project,Values=ostrel-bench --query 'length(ResourceTagMappingList)'
```

The last command should print `0` once the destroy has settled (the tag API lags by minutes). The secrets have a recovery window of 0, so a destroy followed by an apply succeeds. `just bench-aws-down` removes the SSH config itself: its instance died with the environment, and a kept config would point `up` at a dead host. Delete `secrets.auto.tfvars` and the key only when no more cells are to be run. **There is no budget alert** (a decision of the milestone): a forgotten environment keeps costing what the next section says.

## What is left for the maintainer after the cells

Two deferred issues ([#117](https://github.com/naharoo/ostrel/issues/117) and [#118](https://github.com/naharoo/ostrel/issues/118), via [`DEFERRED.md`](../../../docs/DEFERRED.md)) are assigned to the maintainer's run on the deployed environment: the first real reset against real nodes (`bench-cluster reset` replaces every node, and the rig finds them again), and `claim`, `branches`, `waiters` and `herd` under the `bench-runner` ACL on a real Valkey. A run that works through them closes them; the record says so, and a fault in either is recorded as an ADR and in the operations guide, not worked around quietly.

## Cost

These are **estimates**, from AWS's on-demand list prices for us-east-1 as the author recalls them. They are not checked against a bill and prices change: read the pricing pages for the instance types, ElastiCache for Valkey, NAT gateways and VPC interface endpoints before relying on any figure. No account's rates, discounts or credits are known here.

| Resource | What exists | Price class |
|---|---|---|
| Node hosts | 3 × `c7i.large` (x86_64) or 3 × `c7g.large` (arm64), one task each, a 30 GB gp3 volume each | about $0.09 an hour each for `c7i.large`, about $0.07 for `c7g.large`; ECS on EC2 adds nothing |
| The bench host | 1 × `c7i.4xlarge`, a 200 GB gp3 volume | about $0.7 an hour |
| The cache | one primary, no replica by default (each replica adds the same again); only on a Valkey cell | `cache.t4g.medium` about $0.05 to $0.07 an hour; `cache.m7g.large` about $0.13 to $0.16 (Valkey is listed below Redis OSS) |
| The database | one single-AZ instance, a 50 GB gp3 volume; only on an RDS cell | `db.t4g.medium` about $0.07 an hour; `db.m7g.large` about $0.19; the volume cents an hour |
| NAT | one NAT gateway, one Elastic IP | about $0.045 an hour, and about $0.045 for each GB through it (image pulls, toolchains, crates: a few GB for a cell) |
| Endpoints | five interface endpoints (`ssm`, `ssmmessages`, `ec2messages`, `logs`, `secretsmanager`) in one AZ, and the S3 gateway endpoint | about $0.01 an hour for each interface endpoint; the gateway endpoint is free |
| The rest | about 290 GB of gp3 in all, the log group (7 days), six secrets, Cloud Map | about $0.03 an hour for the disks; the rest is cents |

Together that is about **$1.2 an hour** with either architecture and either cache type, **roughly $6 for one cell's session** of five hours (apply, build, the cell's two invocations, pull) and **roughly $30 for leaving the environment up a day**. The whole matrix in one day, with the steps between cells, is **in the order of $15 to $30**. The bench host and the NAT gateway are the largest standing items after the nodes, and all of it is paid whether or not anything runs, which is why the environment is destroyed after the last cell and not between sessions.

## What is in it

| File | What it builds |
|---|---|
| `versions.tf`, `encryption.tf` | OpenTofu and the two providers pinned exactly; state encryption, enforced, its passphrase from `TF_ENCRYPTION` |
| `network.tf`, `security.tf` | the VPC, one private and one public subnet in the zone named by its ID, one NAT gateway, the endpoints, and security groups whose every ingress rule names a group |
| `valkey.tf`, `rds.tf`, `secrets.tf` | the one Backend the variables choose — the cache with its parameter group (`noeviction`) and users, or the database with its parameter group (`rds.force_ssl`, `pg_stat_statements`) and role passwords — and the six secrets |
| `ecs.tf` | the cluster, the three hosts, the node and migrate task definitions, the service (created at zero tasks), Cloud Map |
| `bench_host.tf`, `cloud-init/` | the bench host, its limits and toolchain, the scripts and the environment they read |
| `iam.tf` | the task execution role, the hosts' roles, and `ostrel-bench-agent` |
| `config/ostrel.yaml.tftpl` | the config every node reads, written into the task by an init container |
| `scripts/` | `bench-cluster.sh` (stop, unlink, migrate, start, reset, up), `bench-env.sh`, `bench-aws.sh` (the `just bench-aws-*` recipes) |
| `tests/`, `tests_missing/` | `tofu test` over mocked providers |

## Inputs

`terraform.tfvars.example` names every input. Six have no default and must be supplied: `agent_trusted_role_arn` (your SSO permission-set role's ARN; the trust policy names it and nothing wider) in `terraform.tfvars`, and the five secrets of `secrets.auto.tfvars`, which `just bench-aws-secrets` writes. Beside them, exactly one of `valkey_enabled` and `rds_enabled` must be `true`: both default to `false`, and a plan with both or neither is refused ([ADR 1325](../../../docs/adr/1325-the-bench-environment-builds-exactly-one-backend-chosen-by-a-variable-and-none-by-default.md)). The defaults identify no account: region `us-east-1`, zone ID `use1-az1` (and `use1-az2` for the empty subnet RDS's subnet group demands), image tag `0.1.0`, `node_arch` `x86_64`, cache `cache.t4g.medium` with no replica, database `db.t4g.medium` on PostgreSQL 18, key prefix `ostrel:`.

The state is local and encrypted; set `TF_ENCRYPTION` before any `tofu` command, for example in the gitignored `.envrc` of this directory:

    export TF_ENCRYPTION='key_provider "pbkdf2" "state" { passphrase = "<a long passphrase of your own>" }'

## The Backend's users

| User | May | Held by |
|---|---|---|
| `ostrel-node` | the operations guide's rule over the key prefix | the nodes |
| `bench-runner` | the same rule over `bench-*` (the in-process benchmarks' own keys, which the runbook has them write under `BENCH_HARNESS_KEY_PREFIX`, `bench-remote:`, and never under the nodes' `BENCH_KEY_PREFIX`) and `INFO`, without `SCRIPT FLUSH`, `SCRIPT KILL` and the `FUNCTION` commands | the harness: `eval "$(bench-env)"` on the bench host sets `OSTREL_BENCH_RUNNER_URL`, which is `--backend-url-env` |
| `bench-admin` | `INFO`, `SCAN`, `UNLINK` under the key prefix and `bench-*`, and the connection commands that are not dangerous (no `CLIENT KILL`) | the reset script only, on every shard (the users are one group on each, so one password) |
| `default` | nothing: it is switched off | |

On Postgres the same three parts are roles, which `bench-cluster bootstrap` creates on the applied database (an apply cannot run SQL; [ADR 1326](../../../docs/adr/1326-the-bench-host-bootstraps-the-postgres-roles-and-the-reset-drops-schemas-by-prefix-and-recreates-the-nodes-schema.md)):

| Role | May | Held by |
|---|---|---|
| `ostrel_node` | owns the schema `ostrel` and nothing of the database: the serving role of [ADR 1311](../../../docs/adr/1311-the-serving-role-owns-its-schema-and-holds-nothing-on-the-database.md) | the nodes |
| `bench_runner` | `CREATE` on the database, for the schemas the in-process benchmarks make under `BENCH_HARNESS_SCHEMA_PREFIX` (`bench_remote_`), which the reset's drops reclaim | the harness: `eval "$(bench-env)"` sets `OSTREL_BENCH_RUNNER_URL`, which is `--backend-url-env` |
| `ostrel_admin` | the master role, a member of the other two so it may drop what they own and recreate the nodes' schema | the reset and the bootstrap only |

TLS is forced by the server (`rds.force_ssl`); the bench host verifies the server through the region's RDS truststore its cloud-init installs — the harness through the system roots, psql under `PGSSLMODE=verify-full` with `PGSSLROOTCERT` at the installed bundle — and the nodes encrypt without verifying, which each node says in one startup warning ([ADR 1327](../../../docs/adr/1327-tls-to-the-rds-is-forced-by-the-server-the-host-verifies-through-the-region-truststore-and-the-nodes-encrypt-unverified.md)).

## The reset

The remote rig's reset command is `/usr/local/bin/bench-cluster reset` on the bench host, whichever Backend a cell runs. It reads the service's tasks, takes the service to zero, and waits for each of those tasks to stop; clears the Backend — on Valkey it unlinks every key under each prefix of `BENCH_UNLINK_PREFIXES` (the nodes' prefix, then `bench-`, which holds the harness's `bench-remote:` keyspace of the in-process benchmarks) and no key outside them, on every shard, the first as `BENCH_ADMIN_URL_SECRET` names it and each further one as the secrets of `BENCH_ADMIN_SHARD_URL_SECRETS` name them, in the order of the shards (a failure on any shard ends the reset, with the shards after it not cleared), and on Postgres it drops every schema whose name begins with a prefix of `BENCH_DROP_SCHEMA_PREFIXES` (`ostrel`, then `bench_`, which holds the harness's `bench_remote_` schemas), never the server's own, and recreates the nodes' schema empty, owned by the serving role — runs the migrate task and requires its exit code to be 0, and brings the service back to three tasks. Any failure ends it with status 1, and no step after it runs but one: the service is taken back to three tasks, so a failed reset does not strand the nodes at zero, and the message says whether that succeeded. A restored service is not a completed reset (the keys may be unlinked and migrate not run); run the reset again. **Every node has a new address afterwards**: the rig must resolve `BENCH_NODES_NAME` again, which it does after each reset.

## Check

`just bench-aws-check` runs the pinned OpenTofu (downloaded and verified, under the target directory) over a copy of this directory's `.tf`, `.tftpl`, `.tftest.hcl`, `.sh` and `.yaml` files (no tfvars, state or note): `fmt -check`, `validate`, `test` with mocked providers (it fails unless exactly the expected number of runs passed), the plan that is given nothing, the three shell tests, and `ostrel config check` over both configs tofu renders, the cache's and the database's. It needs a Rust toolchain for the last step. It needs the network (GitHub releases, the OpenTofu registry) and no AWS credential, and it is part of `just ready`.

**In CI** the `ready` job of `.github/workflows/ci.yml` runs `just ready`, and so this check, on a hosted runner that has the Rust toolchain, `curl`, `unzip`, `tar` and `python3` and holds no AWS credential (the script unsets every `AWS_*` variable regardless). There is no separate OpenTofu step: the script fetches its own pinned, checksummed release and refuses any `tofu` the machine has, so an installer action would add a second OpenTofu that nothing uses ([ADR 1213](../../../docs/adr/1213-the-bench-aws-check-runs-a-pinned-opentofu-it-downloads-and-verifies-on-a-copy-of-the-project-and-never-passes-without-running-it.md); decision 43 of [the milestone](../../../docs/milestones/M11.md) is amended to say so).

## Sync and replacement

`just bench-aws-sync` sends the files git tracks and a revision file, and nothing else; a file deleted from git stays on the host until it is removed there. A change to the bench host's cloud-init or scripts replaces the host at the next apply (`user_data_replace_on_change`), so pull the results first (`just bench-aws-pull`); a newer AMI replaces no host. `just bench-aws-ssh` refuses a key at `BENCH_SSH_KEY` that it did not make.

## Trust

The agent role's trust names the role of `agent_trusted_role_arn` and nothing wider, and the permission set behind it is trusted as a whole: `ecs:UpdateService` is scoped to the service, not to what it sets. The trust holds the role's unique id, so recreating that role means applying again.

## Unverified until the first apply

`tofu test` runs over mocked providers, so these meet AWS only at the maintainer's first apply, and a difference is recorded then.

The second apply ran on 2026-12-23 ([the record](../../../docs/benchmarks/aws-2026-12-23.md)), on v0.2.2. New findings: the scale-*down* of the cache goes through `-replace` of the replication group (the in-place change is refused while the apply exits 0, as below), and after it the standalone migrate task cannot place while the three node tasks run — each reserves its container host's CPU whole, so the service goes to zero, migrate runs, and the service comes back. The connections ceiling reproduced; the record carries the instrumented failure.

The first apply ran on 2026-12-22 ([the record](../../../docs/benchmarks/aws-2026-12-22.md)). Differences found: ElastiCache canonicalizes the users' ACL strings, so the configuration now holds the stored forms (otherwise every plan showed drift); the in-place `node_type` change works only upward, and a refused modification still exits 0 (see "Between cells"); and the 60 000 held connections ran but did not reach design — the record says how they failed. The rest of the list met AWS as written. What the mocks could not prove was:

- the exact ACL strings of the three users (ElastiCache accepting `+@connection -@dangerous` before `+info`, `-script|flush`, `-script|kill` and `-function`, and the `&P*` channel patterns and `+config|get`), and that `CLIENT KILL` is among the dangerous commands there;
- the four in-process benchmarks (`claim`, `branches`, `waiters`, `herd`) under the `bench-runner` rule on ElastiCache, and the harness's own `rediss://` connections to the cache (its Redis client with rustls, for them and for the `INFO` readings), which only the local cluster's plain `redis://` has exercised;
- the toolchain of the bench host: `rustup` is installed by the script `https://sh.rustup.rs` serves, which no checksum pins, and the toolchain is the one `rust-toolchain.toml` names;
- the ECS agent working with a one-hop instance metadata service and `ECS_AWSVPC_BLOCK_IMDS=true`, and tasks not reaching the host role;
- the `ssm:ResumeSession` resource pattern;
- the zone's offerings, the init image's pull through the NAT and the TLS roots of the node image;
- the cell-to-cell steps and the figures of the runbook: `node_type` modified in place on a cache that has users and no replica; the CloudWatch dimension `CacheClusterId=ostrel-bench-001` and the `{ $.level = "WARN" || $.level = "ERROR" }` filter over the awslogs lines; the bench host's cloud-init finishing and `cargo build` succeeding on it; `ulimit -n` reading 1048576 in an SSH session; and the whole run, 60 000 held connections included;
- the whole of the RDS option, which no apply has met: that RDS accepts the parameter group (`rds.force_ssl`, `shared_preload_libraries`) and PostgreSQL 18 on `db.t4g.medium` and `db.m7g.large`; the Amazon Linux 2023 package name of psql (`postgresql17`, with 16 and 15 as fallbacks) and the region truststore URL cloud-init fetches; the bootstrap's `GRANT <role> TO <master>` resting on PostgreSQL granting a role's creator ADMIN OPTION on it; the nodes connecting with `insecure_skip_verify` through the forced TLS; the bootstrap's closing `pg_stat_statements_reset()`, which fails the bootstrap if the parameter group's preload has not taken effect or the master role may not run it; and the schema drops under load;
- the strictness of the host's first boot: cloud-init runs one `sh -ec` script, so a step that an earlier shape let fail silently now fails the host, and `cloud-init status --wait` exits 2 on a "degraded" run (cloud-init 23.4 and later), which fails `up` — failing loudly is the safe direction, and a failure here is recorded, not softened;
- the cost figures, which are estimates (see Cost).
