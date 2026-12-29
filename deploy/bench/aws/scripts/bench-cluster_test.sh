#!/usr/bin/env sh
# Tests of bench-cluster.sh against a stand-in `aws` and a stand-in `ostrel-bench` that record what they are asked
# and fail where a case says so. Nothing here reaches a network, a credential or an account.
# Usage: scripts/bench-cluster_test.sh
set -u

here=$(cd "$(dirname "$0")" && pwd)
script=$here/bench-cluster.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/bin"
failures=0
cases=0

cat > "$work/bin/aws" << 'FAKE'
#!/usr/bin/env sh
echo "aws $*" >> "$FAKE_LOG"
case "$*" in *"$FAKE_FAIL"*) [ -n "${FAKE_FAIL:-}" ] && { echo "fake aws failed on: $*" >&2; exit 254; } ;; esac
# A service told to go to zero tasks lists none as running from then on, as ECS does (the default listing is of the
# tasks whose desired status is RUNNING), while the tasks it stopped are DEACTIVATING or STOPPING until the waiter
# below says they stopped; FAKE_STUCK makes that waiter time out, as a task that never stops does.
case "$*" in *"update-service"*"--desired-count 0"*) : > "$FAKE_LOG.zero" ;; esac
case "$1 $2" in
    "secretsmanager get-secret-value")
        case "$*" in
            *postgres-admin-secret*) echo "${FAKE_PG_ADMIN_URL:-postgres://ostrel_admin:fake-admin-pass@db.example:5432/ostrel?sslmode=require}" ;;
            *node-secret*) echo "${FAKE_NODE_URL:-postgres://ostrel_node:fake-node-pass@db.example:5432/ostrel}" ;;
            *runner-secret*) echo "postgres://bench_runner:fake-runner-pass@db.example:5432/ostrel?sslmode=require" ;;
            *shard-admin-1*) echo "rediss://bench-admin:fake-secret-value@cache-1:6379" ;;
            *shard-admin-2*) echo "rediss://bench-admin:fake-secret-value@cache-2:6379" ;;
            *) echo "rediss://bench-admin:fake-secret-value@cache:6379" ;;
        esac
        ;;
    "ecs list-tasks") [ -e "$FAKE_LOG.zero" ] || printf '%s\n' "${FAKE_TASKS:-}" ;;
    "ecs wait") case "$3" in tasks-stopped) [ -z "${FAKE_STUCK:-}" ] || { echo "Waiter TasksStopped failed: Max attempts exceeded" >&2; exit 255; } ;; esac ;;
    "ecs run-task") echo "${FAKE_RUN_TASK:-task-1}" ;;
    "ecs describe-tasks") echo "${FAKE_EXIT_CODE:-0}" ;;
esac
exit 0
FAKE
cat > "$work/bin/ostrel-bench" << 'FAKE'
#!/usr/bin/env sh
echo "ostrel-bench $*" >> "$FAKE_LOG"
case "$*" in *"$FAKE_FAIL"*) [ -n "${FAKE_FAIL:-}" ] && { echo "fake ostrel-bench failed on: $*" >&2; exit 3; } ;; esac
if [ "${OSTREL_BENCH_ADMIN_URL:-}" = "rediss://bench-admin:fake-secret-value@cache:6379" ]; then
    echo "  url-from-the-secret" >> "$FAKE_LOG"
elif [ "${OSTREL_BENCH_ADMIN_URL:-}" = "rediss://bench-admin:fake-secret-value@cache-1:6379" ]; then
    echo "  url-of-shard-1" >> "$FAKE_LOG"
elif [ "${OSTREL_BENCH_ADMIN_URL:-}" = "rediss://bench-admin:fake-secret-value@cache-2:6379" ]; then
    echo "  url-of-shard-2" >> "$FAKE_LOG"
else
    echo "  url-missing-or-other" >> "$FAKE_LOG"
fi
exit 0
FAKE
# The stand-in psql reads its SQL from stdin and its connection from the PG* environment, as the script connects:
# a URL or a password on its command line would sit in every process listing.
cat > "$work/bin/psql" << 'FAKE'
#!/usr/bin/env sh
echo "psql $*" >> "$FAKE_LOG"
echo "  pg:${PGHOST:-}:${PGPORT:-}:${PGDATABASE:-}:${PGUSER:-}:${PGPASSWORD:+password-set}:${PGSSLMODE:-}:${PGSSLROOTCERT:-}" >> "$FAKE_LOG"
sql=$(cat)
printf '%s\n--sql-end--\n' "$sql" >> "$FAKE_LOG.sql"
# On an error the real psql echoes the failing statement to stderr, password and all, which is what the
# bootstrap's masking is for. Its LINE excerpt is clipped to about sixty columns, which can cut the closing
# quote of a PASSWORD literal, so the mask must catch an unterminated clause too.
case "$sql" in *"$FAKE_FAIL"*) [ -n "${FAKE_FAIL:-}" ] && { echo "fake psql failed on: $FAKE_FAIL" >&2; printf 'ERROR:  at statement:\n%s\n' "$sql" >&2; printf 'LINE 2: ...ALTER ROLE "ostrel_node" LOGIN PASSWORD '\''fake-node-pass...\n' >&2; exit 2; } ;; esac
exit 0
FAKE
chmod +x "$work/bin/aws" "$work/bin/ostrel-bench" "$work/bin/psql"

# Runs a command with the environment of a bench host, and what the arguments before the command assign in it
# (NAME=value, which override the defaults below); the log and the output are kept. Nothing is assigned in this
# shell, so that one case cannot leave a value behind for the next.
run_script() {
    : > "$work/log"
    : > "$work/log.sql"
    rm -f "$work/log.zero"
    env -i PATH="$work/bin:/usr/bin:/bin" FAKE_LOG="$work/log" FAKE_FAIL="" FAKE_TASKS="arn-1	arn-2	arn-3" FAKE_STUCK="" FAKE_RUN_TASK=task-1 FAKE_EXIT_CODE=0 \
        BENCH_REGION=r-1 BENCH_CLUSTER=cl BENCH_SERVICE=svc BENCH_MIGRATE_FAMILY=mig BENCH_SUBNET_ID=sn-1 \
        BENCH_SECURITY_GROUP_ID=sg-1 BENCH_NODE_DESIRED_COUNT=3 BENCH_BACKEND=redis BENCH_UNLINK_PREFIXES="ostrel: bench-" \
        BENCH_ADMIN_URL_SECRET=admin-secret \
        "$@" > "$work/out" 2>&1
    status=$?
}

# As run_script, with the environment of a bench host whose Backend is Postgres.
run_postgres() {
    : > "$work/log"
    : > "$work/log.sql"
    rm -f "$work/log.zero"
    env -i PATH="$work/bin:/usr/bin:/bin" FAKE_LOG="$work/log" FAKE_FAIL="" FAKE_TASKS="arn-1	arn-2	arn-3" FAKE_STUCK="" FAKE_RUN_TASK=task-1 FAKE_EXIT_CODE=0 \
        BENCH_REGION=r-1 BENCH_CLUSTER=cl BENCH_SERVICE=svc BENCH_MIGRATE_FAMILY=mig BENCH_SUBNET_ID=sn-1 \
        BENCH_SECURITY_GROUP_ID=sg-1 BENCH_NODE_DESIRED_COUNT=3 BENCH_BACKEND=postgres \
        BENCH_DROP_SCHEMA_PREFIXES="ostrel bench_" BENCH_NODE_SCHEMA=ostrel BENCH_NODE_ROLE=ostrel_node \
        BENCH_ADMIN_URL_SECRET=postgres-admin-secret BENCH_NODE_URL_SECRET=node-secret BENCH_RUNNER_URL_SECRET=runner-secret \
        "$@" > "$work/out" 2>&1
    status=$?
}

omit_postgres_var() { # runs the script on Postgres with one variable of its environment unset
    : > "$work/log"
    : > "$work/log.sql"
    env -i PATH="$work/bin:/usr/bin:/bin" FAKE_LOG="$work/log" \
        BENCH_REGION=r-1 BENCH_CLUSTER=cl BENCH_SERVICE=svc BENCH_MIGRATE_FAMILY=mig BENCH_SUBNET_ID=sn-1 \
        BENCH_SECURITY_GROUP_ID=sg-1 BENCH_NODE_DESIRED_COUNT=3 BENCH_BACKEND=postgres \
        BENCH_DROP_SCHEMA_PREFIXES="ostrel bench_" BENCH_NODE_SCHEMA=ostrel BENCH_NODE_ROLE=ostrel_node \
        BENCH_ADMIN_URL_SECRET=postgres-admin-secret BENCH_NODE_URL_SECRET=node-secret BENCH_RUNNER_URL_SECRET=runner-secret \
        sh -c "unset $1; exec \"\$0\" \"\$@\"" "$script" "${2:-reset}" > "$work/out" 2>&1
    status=$?
}

omit_var() { # runs the script with one variable of its environment unset
    : > "$work/log"
    env -i PATH="$work/bin:/usr/bin:/bin" FAKE_LOG="$work/log" \
        BENCH_REGION=r-1 BENCH_CLUSTER=cl BENCH_SERVICE=svc BENCH_MIGRATE_FAMILY=mig BENCH_SUBNET_ID=sn-1 \
        BENCH_SECURITY_GROUP_ID=sg-1 BENCH_NODE_DESIRED_COUNT=3 BENCH_BACKEND=redis BENCH_UNLINK_PREFIXES="ostrel: bench-" \
        BENCH_ADMIN_URL_SECRET=admin-secret \
        sh -c "unset $1; exec \"\$0\" \"\$@\"" "$script" "${2:-reset}" > "$work/out" 2>&1
    status=$?
}

check() { # name, expected, actual
    cases=$((cases + 1))
    if [ "$2" != "$3" ]; then
        failures=$((failures + 1))
        printf 'FAIL %s\n--- expected\n%s\n--- actual\n%s\n--- what the script printed\n%s\n' "$1" "$2" "$3" "$(cat "$work/out")"
    fi
}

log_of() { cat "$work/log"; }
# Whether the output of the script has a line that begins "bench-cluster: " and, given a word, names it.
says() { if grep -q "^bench-cluster: .*$1" "$work/out"; then echo yes; else echo no; fi; }
without_url_lines() { grep -v '^  ' "$work/log" || true; }

service_down="aws ecs update-service --region r-1 --cluster cl --service svc --desired-count 0 --output text --query service.serviceName"
down_waited="aws ecs wait services-stable --region r-1 --cluster cl --services svc"
tasks_listed="aws ecs list-tasks --region r-1 --cluster cl --service-name svc --query taskArns --output text"
old_stopped="aws ecs wait tasks-stopped --region r-1 --cluster cl --tasks arn-1 arn-2 arn-3"
secret_read="aws secretsmanager get-secret-value --region r-1 --secret-id admin-secret --query SecretString --output text"
unlink_nodes="ostrel-bench unlink --backend-url-env OSTREL_BENCH_ADMIN_URL --key-prefix ostrel:"
unlink_harness="ostrel-bench unlink --backend-url-env OSTREL_BENCH_ADMIN_URL --key-prefix bench-"
task_run="aws ecs run-task --region r-1 --cluster cl --task-definition mig --launch-type EC2 --count 1 --network-configuration awsvpcConfiguration={subnets=[sn-1],securityGroups=[sg-1],assignPublicIp=DISABLED} --query tasks[0].taskArn --output text"
task_waited="aws ecs wait tasks-stopped --region r-1 --cluster cl --tasks task-1"
task_read="aws ecs describe-tasks --region r-1 --cluster cl --tasks task-1 --query tasks[0].containers[?name==\`ostrel\`].exitCode|[0] --output text"
service_up="aws ecs update-service --region r-1 --cluster cl --service svc --desired-count 3 --output text --query service.serviceName"
up_waited=$down_waited

expected_reset=$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read" "$unlink_nodes" "$unlink_harness" "$task_run" "$task_waited" "$task_read" "$service_up" "$up_waited")

# --- the whole reset, in its order: nodes down, keys under each prefix unlinked, migrate, nodes back.
run_script sh "$script" reset
check "reset exits 0" 0 "$status"
check "reset runs its steps in order" "$expected_reset" "$(without_url_lines)"
check "reset hands the unlink the admin URL from the secret and nothing else" "2" "$(grep -c '^  url-from-the-secret$' "$work/log")"
check "reset never prints the admin URL" "0" "$(grep -c 'fake-secret-value' "$work/out")"
check "reset never puts the admin URL on a command line" "0" "$(grep -c 'fake-secret-value' "$work/log")"

# --- the parts alone.
run_script sh "$script" stop
check "stop exits 0" 0 "$status"
check "stop reads the tasks, takes the service to zero, waits for it, and waits for each task read to stop" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped")" "$(without_url_lines)"

# --- every shard is cleared: the first by its secret, each further one by a secret of its own, in order.
secret_read_1="aws secretsmanager get-secret-value --region r-1 --secret-id shard-admin-1 --query SecretString --output text"
secret_read_2="aws secretsmanager get-secret-value --region r-1 --secret-id shard-admin-2 --query SecretString --output text"
run_script BENCH_ADMIN_SHARD_URL_SECRETS="shard-admin-1 shard-admin-2" sh "$script" unlink
check "unlink on three shards exits 0" 0 "$status"
check "unlink on three shards reads each secret in order and unlinks each prefix on each shard" "$(printf '%s\n' "$secret_read" "$unlink_nodes" "$unlink_harness" "$secret_read_1" "$unlink_nodes" "$unlink_harness" "$secret_read_2" "$unlink_nodes" "$unlink_harness")" "$(without_url_lines)"
check "unlink on three shards hands each unlink the URL of its own shard" "$(printf '%s\n' url-from-the-secret url-from-the-secret url-of-shard-1 url-of-shard-1 url-of-shard-2 url-of-shard-2)" "$(grep '^  url-' "$work/log" | sed 's/^  //')"

run_script BENCH_ADMIN_SHARD_URL_SECRETS="shard-admin-1 shard-admin-2" sh "$script" reset
check "reset on three shards exits 0" 0 "$status"
check "reset on three shards unlinks the keys under both prefixes on every shard, between the stop and the migrate" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read" "$unlink_nodes" "$unlink_harness" "$secret_read_1" "$unlink_nodes" "$unlink_harness" "$secret_read_2" "$unlink_nodes" "$unlink_harness" "$task_run" "$task_waited" "$task_read" "$service_up" "$up_waited")" "$(without_url_lines)"

run_script BENCH_ADMIN_SHARD_URL_SECRETS="shard-admin-1 shard-admin-2" FAKE_FAIL="--key-prefix bench-" sh "$script" unlink
check "an unlink that fails on the first shard stops before the next shard" "1" "$status"
check "an unlink that fails on the first shard reads no further secret" "$(printf '%s\n' "$secret_read" "$unlink_nodes" "$unlink_harness")" "$(without_url_lines)"

run_script BENCH_ADMIN_SHARD_URL_SECRETS="shard-admin-1 shard-admin-2" FAKE_FAIL="shard-admin-2" sh "$script" unlink
check "a secret of a later shard that cannot be read fails the unlink" "1" "$status"
check "the failure names the secret of that shard" "yes" "$(says 'shard-admin-2')"

run_script sh "$script" unlink
check "unlink exits 0" 0 "$status"
check "unlink reads the secret and unlinks each prefix" "$(printf '%s\n' "$secret_read" "$unlink_nodes" "$unlink_harness")" "$(without_url_lines)"

run_script sh "$script" migrate
check "migrate exits 0" 0 "$status"
check "migrate runs the task, waits for it and reads its exit code" "$(printf '%s\n' "$task_run" "$task_waited" "$task_read")" "$(without_url_lines)"

run_script sh "$script" start
check "start exits 0" 0 "$status"
check "start sets the count and waits" "$(printf '%s\n' "$service_up" "$up_waited")" "$(without_url_lines)"

run_script sh "$script" up
check "up exits 0" 0 "$status"
check "up stops the nodes first, which frees a host for the migrate task, then migrates and starts, and touches no key" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$task_run" "$task_waited" "$task_read" "$service_up" "$up_waited")" "$(without_url_lines)"

# --- one prefix, and what the prefixes may not be: refused before the nodes are touched.
run_script BENCH_UNLINK_PREFIXES="only:" sh "$script" unlink
check "one prefix is unlinked alone" "$(printf '%s\n' "$secret_read" "ostrel-bench unlink --backend-url-env OSTREL_BENCH_ADMIN_URL --key-prefix only:")" "$(without_url_lines)"

for bad in "" " " "*" "ostrel:*" "a?" "a[b]" 'a\b'; do
    run_script "BENCH_UNLINK_PREFIXES=$bad" sh "$script" reset
    check "reset refuses the prefix list '$bad'" "1" "$status"
    check "reset touches nothing before refusing '$bad'" "" "$(log_of)"
done
for bad in "ostrel" "ostrel: bench" "ostrel:x" "bench-x"; do
    run_script "BENCH_UNLINK_PREFIXES=$bad" sh "$script" reset
    check "reset refuses the prefix list '$bad', which has a prefix that ends in no separator" "1" "$status"
    check "reset says which prefix does not end in : or - for '$bad'" "yes" "$(says 'does not end in : or -')"
    check "reset touches nothing before refusing '$bad'" "" "$(log_of)"
done
for bad in "" "*" "ostrel" "a?"; do
    run_script "BENCH_UNLINK_PREFIXES=$bad" sh "$script" unlink
    check "unlink alone refuses the prefix list '$bad'" "1" "$status"
    check "unlink alone touches nothing, not even the secret, before refusing '$bad'" "" "$(log_of)"
done
run_script "BENCH_UNLINK_PREFIXES=ostrel: *" sh "$script" reset
check "reset refuses a list with one glob" "1" "$status"
check "reset touches nothing before refusing a list with one glob" "" "$(log_of)"

# --- every step that fails ends the script non-zero, no later step but the restore of the service runs, and the
# service is taken back to its count: a reset that fails leaves the nodes up, not stranded at zero.
restored="$(printf '%s\n' "$service_up" "$up_waited")"
fail_at() { # name, substring of the failing command, the steps that ran up to and including it, what follows them
    run_script "FAKE_FAIL=$2" sh "$script" reset
    check "reset fails when $1 fails" "1" "$status"
    check "reset restores the service when $1 fails" "$3
${4:-$restored}" "$(without_url_lines)"
    check "reset says what failed when $1 fails" "yes" "$(says '')"
    check "reset says it restored the service when $1 fails" "yes" "$(says 'the service is back at 3 tasks')"
    check "reset says the reset is not complete when $1 fails" "yes" "$(says 'the reset did not complete')"
}
fail_at "listing the tasks of the service" "list-tasks" "$tasks_listed"
fail_at "taking the service down" "--desired-count 0" "$(printf '%s\n' "$tasks_listed" "$service_down")"
fail_at "waiting for the tasks the service had to stop" "--tasks arn-1" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped")"
fail_at "reading the secret" "get-secret-value" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read")"
fail_at "the unlink of the nodes' prefix" "--key-prefix ostrel:" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read" "$unlink_nodes")"
fail_at "the unlink of the harness's prefix" "--key-prefix bench-" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read" "$unlink_nodes" "$unlink_harness")"
fail_at "starting the migrate task" "run-task" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read" "$unlink_nodes" "$unlink_harness" "$task_run")"
fail_at "waiting for the migrate task" "--tasks task-1" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read" "$unlink_nodes" "$unlink_harness" "$task_run" "$task_waited")"

# A failure that the restore meets again cannot be restored: the script says so, and still exits 1.
run_script "FAKE_FAIL=--desired-count 3" sh "$script" reset
check "reset fails when bringing the service back fails" "1" "$status"
check "reset tries once more to bring the service back" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read" "$unlink_nodes" "$unlink_harness" "$task_run" "$task_waited" "$task_read" "$service_up" "$service_up")" "$(without_url_lines)"
check "reset says the service was not restored when bringing it back fails" "yes" "$(says 'the service could not be restored')"
check "reset names the step that failed when bringing the service back fails" "yes" "$(says 'could not be taken to 3 tasks')"

run_script "FAKE_FAIL=wait services-stable" sh "$script" reset
check "reset fails when the service does not settle" "1" "$status"
check "reset tries to restore the service when it does not settle" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$service_up" "$up_waited")" "$(without_url_lines)"
check "reset says the service could not be restored when it does not settle" "yes" "$(says 'the service could not be restored')"

run_script FAKE_EXIT_CODE=1 sh "$script" reset
check "a failed migrate is named with its cause beside the restore" "yes" "$(says "the migrate task ended with exit code '1'")"
check "a failed migrate warns that the keys may be unlinked and not migrated" "yes" "$(says 'may be unlinked')"

run_script FAKE_STUCK=yes sh "$script" reset
check "reset fails when a task of the service never stops, though the service lists none as running" "1" "$status"
check "reset unlinks nothing while a task is still stopping" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$service_up" "$up_waited")" "$(without_url_lines)"
check "reset says which tasks did not stop" "yes" "$(says 'arn-1')"

run_script FAKE_TASKS= sh "$script" reset
check "reset with no task to stop waits for none and goes on" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$secret_read" "$unlink_nodes" "$unlink_harness" "$task_run" "$task_waited" "$task_read" "$service_up" "$up_waited")" "$(without_url_lines)"
check "reset with no task to stop exits 0" 0 "$status"

hundred_and_one=$(i=1; while [ "$i" -le 101 ]; do printf 'a%s\t' "$i"; i=$((i + 1)); done)
run_script "FAKE_TASKS=$hundred_and_one" sh "$script" stop
check "stop waits for 101 tasks in two calls, because the API takes 100" "2" "$(grep -c '^aws ecs wait tasks-stopped' "$work/log")"
check "stop's first wait names 100 tasks" "100" "$(grep '^aws ecs wait tasks-stopped' "$work/log" | sed -n 1p | sed 's/.*--tasks //' | wc -w | tr -d ' ')"
check "stop's second wait names the 101st task" "aws ecs wait tasks-stopped --region r-1 --cluster cl --tasks a101" "$(grep '^aws ecs wait tasks-stopped' "$work/log" | sed -n 2p)"

run_script FAKE_RUN_TASK=None sh "$script" reset
check "reset fails when the migrate task did not start" "1" "$status"
check "reset brings the service back when the migrate task did not start" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read" "$unlink_nodes" "$unlink_harness" "$task_run" "$service_up" "$up_waited")" "$(without_url_lines)"

run_script FAKE_EXIT_CODE=1 sh "$script" reset
check "reset fails when the migrate task exits non-zero" "1" "$status"
check "reset brings the service back when the migrate task exits non-zero" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$secret_read" "$unlink_nodes" "$unlink_harness" "$task_run" "$task_waited" "$task_read" "$service_up" "$up_waited")" "$(without_url_lines)"

run_script FAKE_EXIT_CODE=None sh "$script" migrate
check "migrate fails when the container reports no exit code" "1" "$status"

# --- an input that is missing is named, and nothing runs.
for name in BENCH_REGION BENCH_CLUSTER BENCH_SERVICE BENCH_MIGRATE_FAMILY BENCH_SUBNET_ID BENCH_SECURITY_GROUP_ID BENCH_NODE_DESIRED_COUNT BENCH_BACKEND BENCH_UNLINK_PREFIXES BENCH_ADMIN_URL_SECRET; do
    omit_var "$name" reset
    check "reset without $name exits 1" "1" "$status"
    check "reset without $name names it" "yes" "$(says "$name")"
    check "reset without $name touches nothing" "" "$(log_of)"
done

run_script sh "$script" frobnicate
check "an unknown command exits 2" "2" "$status"
check "an unknown command touches nothing" "" "$(log_of)"
run_script sh "$script"
check "no command exits 2" "2" "$status"

run_script BENCH_BACKEND=mysql sh "$script" reset
check "an unknown Backend exits 1" "1" "$status"
check "an unknown Backend is named" "yes" "$(says 'mysql')"
check "an unknown Backend touches nothing" "" "$(log_of)"

# =============================================================== the Backend is Postgres (BENCH_BACKEND=postgres)

pg_secret_read="aws secretsmanager get-secret-value --region r-1 --secret-id postgres-admin-secret --query SecretString --output text"
node_secret_read="aws secretsmanager get-secret-value --region r-1 --secret-id node-secret --query SecretString --output text"
runner_secret_read="aws secretsmanager get-secret-value --region r-1 --secret-id runner-secret --query SecretString --output text"
psql_run="psql -v ON_ERROR_STOP=1 --quiet --no-psqlrc"
pg_connection="  pg:db.example:5432:ostrel:ostrel_admin:password-set:verify-full:/etc/pki/ca-trust/source/anchors/rds-r-1.pem"

expected_pg_reset=$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$pg_secret_read" "$psql_run" "$psql_run" "$psql_run" "$task_run" "$task_waited" "$task_read" "$service_up" "$up_waited")

# --- the whole reset on Postgres, in its order: nodes down, the schemas under each prefix dropped and the nodes'
# schema recreated, migrate, nodes back.
run_postgres sh "$script" reset
check "pg reset exits 0" 0 "$status"
check "pg reset runs its steps in order, with one psql per prefix and one for the schema" "$expected_pg_reset" "$(without_url_lines)"
check "pg reset connects as the admin role through the environment, never the command line, and psql verifies the server against the truststore cloud-init installed" "3" "$(grep -c "^$pg_connection\$" "$work/log")"
check "pg reset never prints a password" "0" "$(grep -c 'fake-admin-pass' "$work/out")"
check "pg reset never puts a password or a URL on a command line" "0" "$(grep -cE 'fake-admin-pass|postgres://' "$work/log")"
check "pg reset drops with one statement per schema found" "2" "$(grep -c "DROP SCHEMA %I CASCADE" "$work/log.sql")"
check "pg reset drops what begins with the nodes' schema prefix" "1" "$(grep -c "left(nspname, 6) = 'ostrel'" "$work/log.sql")"
check "pg reset drops what begins with the harness's schema prefix" "1" "$(grep -c "left(nspname, 6) = 'bench_'" "$work/log.sql")"
check "pg reset never touches the server's own schemas" "2" "$(grep -c "nspname NOT IN ('public', 'information_schema') AND nspname NOT LIKE 'pg\\\\_%'" "$work/log.sql")"
check "pg reset recreates the nodes' schema owned by the serving role" "1" "$(grep -c 'CREATE SCHEMA IF NOT EXISTS "ostrel" AUTHORIZATION "ostrel_node"' "$work/log.sql")"
check "pg reset does not touch the roles" "0" "$(grep -cE 'CREATE ROLE|ALTER ROLE' "$work/log.sql")"

# --- the parts alone.
run_postgres sh "$script" drop-schemas
check "drop-schemas exits 0" 0 "$status"
check "drop-schemas reads the admin secret and runs its three psql" "$(printf '%s\n' "$pg_secret_read" "$psql_run" "$psql_run" "$psql_run")" "$(without_url_lines)"

run_postgres sh "$script" bootstrap
check "bootstrap exits 0" 0 "$status"
check "bootstrap reads the three URLs and runs one psql as the admin" "$(printf '%s\n' "$pg_secret_read" "$node_secret_read" "$runner_secret_read" "$psql_run")" "$(without_url_lines)"
check "bootstrap connects as the admin role through the environment" "1" "$(grep -c "^$pg_connection\$" "$work/log")"
check "bootstrap creates or renews both roles with the passwords of their URLs" "2" "$(grep -c "CREATE ROLE" "$work/log.sql")"
check "bootstrap renews a role that already exists" "2" "$(grep -c "ALTER ROLE" "$work/log.sql")"
check "bootstrap hands the serving role's password only to the server, in both branches of its upsert" "2" "$(grep -c "fake-node-pass" "$work/log.sql")"
check "bootstrap hands the runner's password only to the server, in both branches of its upsert" "2" "$(grep -c "fake-runner-pass" "$work/log.sql")"
check "bootstrap puts no password on a command line" "0" "$(grep -cE 'fake-node-pass|fake-runner-pass|fake-admin-pass' "$work/log")"
check "bootstrap prints no password" "0" "$(grep -cE 'fake-node-pass|fake-runner-pass|fake-admin-pass' "$work/out")"
check "bootstrap lets the admin drop what the two roles own" "1" "$(grep -c 'GRANT "ostrel_node" TO "ostrel_admin"; GRANT "bench_runner" TO "ostrel_admin";' "$work/log.sql")"
check "bootstrap lets the runner create its prefixed schemas" "1" "$(grep -c 'GRANT CREATE ON DATABASE "ostrel" TO "bench_runner";' "$work/log.sql")"
check "bootstrap installs pg_stat_statements" "1" "$(grep -c 'CREATE EXTENSION IF NOT EXISTS pg_stat_statements;' "$work/log.sql")"
check "bootstrap creates the nodes' schema owned by the serving role" "1" "$(grep -c 'CREATE SCHEMA IF NOT EXISTS "ostrel" AUTHORIZATION "ostrel_node";' "$work/log.sql")"
check "bootstrap revokes the TEMPORARY every database grants PUBLIC, as the conformance least-privilege harness does" "1" "$(grep -c 'REVOKE TEMPORARY ON DATABASE "ostrel" FROM PUBLIC;' "$work/log.sql")"
check "bootstrap's last statement empties pg_stat_statements, where its passwords would otherwise stay readable" "SELECT pg_stat_statements_reset();" "$(grep -v '^--sql-end--$' "$work/log.sql" | tail -1)"

# --- a failed bootstrap echoes the failing statement, as psql does, and the passwords in it are masked.
run_postgres "FAKE_FAIL=CREATE EXTENSION" sh "$script" bootstrap
check "a failed bootstrap exits 1" "1" "$status"
check "a failed bootstrap prints no password, though psql echoed the statements" "0" "$(grep -cE 'fake-node-pass|fake-runner-pass|fake-admin-pass' "$work/out")"
check "a failed bootstrap shows each PASSWORD clause masked" "4" "$(grep -c "PASSWORD '<masked>'" "$work/out")"
check "a clipped LINE excerpt whose closing quote the clip cut is masked too" "1" "$(grep -c "PASSWORD '<masked>\$" "$work/out")"
check "a failed bootstrap still says what failed" "yes" "$(says 'the roles could not be bootstrapped')"

run_postgres sh "$script" up
check "pg up exits 0" 0 "$status"
check "pg up stops, migrates and starts: the bootstrap runs on the bench host, which alone reaches the database" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$task_run" "$task_waited" "$task_read" "$service_up" "$up_waited")" "$(without_url_lines)"
check "pg up touches no schema and no role" "" "$(cat "$work/log.sql")"

# --- a command of the other Backend is refused before anything runs.
run_postgres sh "$script" unlink
check "unlink on postgres is refused" "1" "$status"
check "unlink on postgres names the Backend" "yes" "$(says 'postgres')"
check "unlink on postgres touches nothing" "" "$(log_of)"
run_script sh "$script" drop-schemas
check "drop-schemas on redis is refused" "1" "$status"
check "drop-schemas on redis touches nothing" "" "$(log_of)"
run_script sh "$script" bootstrap
check "bootstrap on redis is refused" "1" "$status"
check "bootstrap on redis touches nothing" "" "$(log_of)"

# --- what a schema prefix may not be: refused before the nodes are touched. A prefix of one or two characters
# would sweep schemas that are not the bench's, so three characters is the shortest prefix taken.
for bad in "ab" "a" "ostrel b_"; do
    run_postgres "BENCH_DROP_SCHEMA_PREFIXES=$bad" sh "$script" reset
    check "pg reset refuses the short prefix list '$bad'" "1" "$status"
    check "pg reset says which prefix is shorter than three characters for '$bad'" "yes" "$(says 'shorter than three characters')"
    check "pg reset touches nothing before refusing the short '$bad'" "" "$(log_of)"
done
run_postgres BENCH_DROP_SCHEMA_PREFIXES="ost bench_" sh "$script" drop-schemas
check "a prefix of exactly three characters is taken" 0 "$status"
check "the three-character prefix is the one dropped under" "1" "$(grep -c "left(nspname, 3) = 'ost'" "$work/log.sql")"

for bad in "" " " "Bench" "a-b" "a;b" "a*" "pg_x" "ostrel pg_temp" "1abc" 'a"b'; do
    run_postgres "BENCH_DROP_SCHEMA_PREFIXES=$bad" sh "$script" reset
    check "pg reset refuses the prefix list '$bad'" "1" "$status"
    check "pg reset touches nothing before refusing '$bad'" "" "$(log_of)"
done
run_postgres BENCH_NODE_SCHEMA="Ostrel" sh "$script" reset
check "pg reset refuses a schema that is no identifier" "1" "$status"
check "pg reset touches nothing before refusing the schema" "" "$(log_of)"
run_postgres BENCH_NODE_ROLE="ostrel;drop" sh "$script" reset
check "pg reset refuses a role that is no identifier" "1" "$status"
check "pg reset touches nothing before refusing the role" "" "$(log_of)"

# --- a failing step of the Postgres reset ends it, restores the service, and exits 1.
run_postgres "FAKE_FAIL=DROP SCHEMA" sh "$script" reset
check "pg reset fails when a drop fails" "1" "$status"
check "pg reset restores the service when a drop fails" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$pg_secret_read" "$psql_run" "$service_up" "$up_waited")" "$(without_url_lines)"
check "pg reset says it restored the service when a drop fails" "yes" "$(says 'the service is back at 3 tasks')"
check "pg reset says the reset is not complete when a drop fails" "yes" "$(says 'the reset did not complete')"
run_postgres "FAKE_FAIL=get-secret-value" sh "$script" reset
check "pg reset fails when the admin URL cannot be read" "1" "$status"
check "pg reset restores the service when the admin URL cannot be read" "$(printf '%s\n' "$tasks_listed" "$service_down" "$down_waited" "$old_stopped" "$pg_secret_read" "$service_up" "$up_waited")" "$(without_url_lines)"

# --- a secret that is not a Postgres URL is named and nothing reaches the server.
run_postgres FAKE_NODE_URL="rediss://bench:x@cache:6379" sh "$script" bootstrap
check "bootstrap refuses a node secret that is not a postgres URL" "1" "$status"
check "bootstrap names the secret it refused" "yes" "$(says 'node-secret')"
check "bootstrap runs no psql on a refused secret" "0" "$(grep -c '^psql' "$work/log")"
run_postgres FAKE_PG_ADMIN_URL="not-a-url" sh "$script" drop-schemas
check "drop-schemas refuses an admin secret that is not a postgres URL" "1" "$status"
check "drop-schemas runs no psql on a refused secret" "0" "$(grep -c '^psql' "$work/log")"

# --- an input that is missing on Postgres is named, and nothing runs.
for name in BENCH_DROP_SCHEMA_PREFIXES BENCH_NODE_SCHEMA BENCH_NODE_ROLE BENCH_NODE_URL_SECRET BENCH_RUNNER_URL_SECRET BENCH_ADMIN_URL_SECRET; do
    omit_postgres_var "$name" reset
    check "pg reset without $name exits 1" "1" "$status"
    check "pg reset without $name names it" "yes" "$(says "$name")"
    check "pg reset without $name touches nothing" "" "$(log_of)"
done

if [ "$failures" -ne 0 ]; then
    printf '%s of %s checks failed\n' "$failures" "$cases"
    exit 1
fi
printf 'bench-cluster_test: %s checks passed\n' "$cases"
