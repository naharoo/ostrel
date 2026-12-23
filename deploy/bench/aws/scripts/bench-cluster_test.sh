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
    "secretsmanager get-secret-value") echo "rediss://bench-admin:fake-secret-value@cache:6379" ;;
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
else
    echo "  url-missing-or-other" >> "$FAKE_LOG"
fi
exit 0
FAKE
chmod +x "$work/bin/aws" "$work/bin/ostrel-bench"

# Runs a command with the environment of a bench host, and what the arguments before the command assign in it
# (NAME=value, which override the defaults below); the log and the output are kept. Nothing is assigned in this
# shell, so that one case cannot leave a value behind for the next.
run_script() {
    : > "$work/log"
    rm -f "$work/log.zero"
    env -i PATH="$work/bin:/usr/bin:/bin" FAKE_LOG="$work/log" FAKE_FAIL="" FAKE_TASKS="arn-1	arn-2	arn-3" FAKE_STUCK="" FAKE_RUN_TASK=task-1 FAKE_EXIT_CODE=0 \
        BENCH_REGION=r-1 BENCH_CLUSTER=cl BENCH_SERVICE=svc BENCH_MIGRATE_FAMILY=mig BENCH_SUBNET_ID=sn-1 \
        BENCH_SECURITY_GROUP_ID=sg-1 BENCH_NODE_DESIRED_COUNT=3 BENCH_UNLINK_PREFIXES="ostrel: bench-" \
        BENCH_ADMIN_URL_SECRET=admin-secret \
        "$@" > "$work/out" 2>&1
    status=$?
}

omit_var() { # runs the script with one variable of its environment unset
    : > "$work/log"
    env -i PATH="$work/bin:/usr/bin:/bin" FAKE_LOG="$work/log" \
        BENCH_REGION=r-1 BENCH_CLUSTER=cl BENCH_SERVICE=svc BENCH_MIGRATE_FAMILY=mig BENCH_SUBNET_ID=sn-1 \
        BENCH_SECURITY_GROUP_ID=sg-1 BENCH_NODE_DESIRED_COUNT=3 BENCH_UNLINK_PREFIXES="ostrel: bench-" \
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
without_url_lines() { grep -v '^  url-' "$work/log" || true; }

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
for name in BENCH_REGION BENCH_CLUSTER BENCH_SERVICE BENCH_MIGRATE_FAMILY BENCH_SUBNET_ID BENCH_SECURITY_GROUP_ID BENCH_NODE_DESIRED_COUNT BENCH_UNLINK_PREFIXES BENCH_ADMIN_URL_SECRET; do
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

if [ "$failures" -ne 0 ]; then
    printf '%s of %s checks failed\n' "$failures" "$cases"
    exit 1
fi
printf 'bench-cluster_test: %s checks passed\n' "$cases"
