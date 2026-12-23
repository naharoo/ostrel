#!/usr/bin/env sh
# Moves the nodes of the bench environment: down, their Backend keys unlinked, migrated, and back up.
#
#   bench-cluster.sh stop      the service to zero tasks, and each task it had stopped
#   bench-cluster.sh unlink    every key under each prefix of BENCH_UNLINK_PREFIXES, as bench-admin
#   bench-cluster.sh migrate   the migrate task, run once, which must exit 0
#   bench-cluster.sh start     the service to BENCH_NODE_DESIRED_COUNT tasks, stable
#   bench-cluster.sh reset     stop, unlink, migrate, start: what the remote rig runs before each benchmark
#   bench-cluster.sh up        stop, migrate, start: what `just bench-aws-up` runs after an apply
#
# Every task of a restarted service is a new task with a new address: the Cloud Map name answers with other
# addresses afterwards, so whatever resolved it before a reset must resolve it again. A step that fails ends the script
# with status 1 and no later step runs; the nodes are then left as that step left them. The exception is reset, which
# takes the service back to its count when one of its own steps fails, so that a failure does not strand the fleet at
# zero tasks; it still ends with status 1, because a restored service is not a completed reset.
#
# The environment names the cluster and what it holds; none of it is a secret. The bench-admin URL is read from
# Secrets Manager when a key is unlinked, handed to the harness in the environment, and never printed.
set -eu

fail() {
    echo "bench-cluster: $*" >&2
    exit 1
}

usage() {
    echo "usage: bench-cluster.sh stop | unlink | migrate | start | reset | up" >&2
    exit 2
}

command_name=${1:-}
case "$command_name" in
    stop | unlink | migrate | start | reset | up) ;;
    *) usage ;;
esac

for name in BENCH_REGION BENCH_CLUSTER BENCH_SERVICE BENCH_MIGRATE_FAMILY BENCH_SUBNET_ID BENCH_SECURITY_GROUP_ID \
    BENCH_NODE_DESIRED_COUNT BENCH_UNLINK_PREFIXES BENCH_ADMIN_URL_SECRET; do
    [ -n "$(printenv "$name" || true)" ] || fail "$name is not set"
done

# A prefix is made of letters, digits and . _ - : and ends in : or -; an empty list is refused, because a reset that
# unlinks under no prefix has not reset anything, and a glob character is refused, because a prefix is not a pattern.
check_prefixes() {
    set -f
    count=0
    # shellcheck disable=SC2086 # the list is split on whitespace on purpose, with globbing off
    for prefix in $BENCH_UNLINK_PREFIXES; do
        count=$((count + 1))
        case "$prefix" in
            *[!A-Za-z0-9_.:-]*) fail "the key prefix '$prefix' holds a character a prefix may not" ;;
            *: | *-) ;;
            *) fail "the key prefix '$prefix' does not end in : or -" ;;
        esac
    done
    set +f
    [ "$count" -gt 0 ] || fail "BENCH_UNLINK_PREFIXES holds no prefix: nothing would be unlinked"
}


# The tasks are read before the service is told to go to zero: from then on the default listing, which is of the tasks
# whose desired status is RUNNING, no longer shows a task that is DEACTIVATING or STOPPING, and an empty list there
# proves nothing. Those tasks are waited for by name, a hundred at a time, which is what the API takes.
wait_tasks_stopped() {
    set -f
    batch=""
    count=0
    # shellcheck disable=SC2086 # the list is split on whitespace on purpose, with globbing off
    for task_arn in $1; do
        batch="$batch $task_arn"
        count=$((count + 1))
        if [ "$count" -eq 100 ]; then
            wait_batch
            batch=""
            count=0
        fi
    done
    [ "$count" -eq 0 ] || wait_batch
    set +f
}

wait_batch() {
    # shellcheck disable=SC2086 # the batch is split on whitespace on purpose, with globbing off
    aws ecs wait tasks-stopped --region "$BENCH_REGION" --cluster "$BENCH_CLUSTER" --tasks $batch \
        || fail "these tasks of the service did not stop:$batch"
}

stop_service() {
    running=$(aws ecs list-tasks --region "$BENCH_REGION" --cluster "$BENCH_CLUSTER" --service-name "$BENCH_SERVICE" \
        --query taskArns --output text) || fail "the tasks of the service could not be listed"
    aws ecs update-service --region "$BENCH_REGION" --cluster "$BENCH_CLUSTER" --service "$BENCH_SERVICE" \
        --desired-count 0 --output text --query service.serviceName > /dev/null \
        || fail "the service could not be taken to zero tasks"
    aws ecs wait services-stable --region "$BENCH_REGION" --cluster "$BENCH_CLUSTER" --services "$BENCH_SERVICE" \
        || fail "the service did not settle at zero tasks"
    case "$running" in
        "" | None) ;;
        *) wait_tasks_stopped "$running" ;;
    esac
}

unlink_prefixes() {
    OSTREL_BENCH_ADMIN_URL=$(aws secretsmanager get-secret-value --region "$BENCH_REGION" \
        --secret-id "$BENCH_ADMIN_URL_SECRET" --query SecretString --output text) \
        || fail "the bench-admin URL could not be read from Secrets Manager"
    export OSTREL_BENCH_ADMIN_URL
    set -f
    # shellcheck disable=SC2086 # the list is split on whitespace on purpose, with globbing off
    for prefix in $BENCH_UNLINK_PREFIXES; do
        "${BENCH_HARNESS:-ostrel-bench}" unlink --backend-url-env OSTREL_BENCH_ADMIN_URL --key-prefix "$prefix" \
            || fail "the keys under '$prefix' could not be unlinked"
    done
    set +f
    unset OSTREL_BENCH_ADMIN_URL
}

migrate() {
    task=$(aws ecs run-task --region "$BENCH_REGION" --cluster "$BENCH_CLUSTER" --task-definition "$BENCH_MIGRATE_FAMILY" \
        --launch-type EC2 --count 1 \
        --network-configuration "awsvpcConfiguration={subnets=[$BENCH_SUBNET_ID],securityGroups=[$BENCH_SECURITY_GROUP_ID],assignPublicIp=DISABLED}" \
        --query 'tasks[0].taskArn' --output text) || fail "the migrate task could not be run"
    case "$task" in
        "" | None) fail "the migrate task did not start: ECS placed no task" ;;
    esac
    aws ecs wait tasks-stopped --region "$BENCH_REGION" --cluster "$BENCH_CLUSTER" --tasks "$task" \
        || fail "the migrate task did not stop"
    # shellcheck disable=SC2016 # the backticks are JMESPath's literal, not a command substitution
    code=$(aws ecs describe-tasks --region "$BENCH_REGION" --cluster "$BENCH_CLUSTER" --tasks "$task" \
        --query 'tasks[0].containers[?name==`ostrel`].exitCode|[0]' --output text) \
        || fail "the exit code of the migrate task could not be read"
    [ "$code" = 0 ] || fail "the migrate task ended with exit code '$code'"
}

start_service() {
    aws ecs update-service --region "$BENCH_REGION" --cluster "$BENCH_CLUSTER" --service "$BENCH_SERVICE" \
        --desired-count "$BENCH_NODE_DESIRED_COUNT" --output text --query service.serviceName > /dev/null \
        || fail "the service could not be taken to $BENCH_NODE_DESIRED_COUNT tasks"
    aws ecs wait services-stable --region "$BENCH_REGION" --cluster "$BENCH_CLUSTER" --services "$BENCH_SERVICE" \
        || fail "the service did not settle at $BENCH_NODE_DESIRED_COUNT tasks"
}

case "$command_name" in
    stop) stop_service ;;
    unlink)
        check_prefixes
        unlink_prefixes
        ;;
    migrate) migrate ;;
    start) start_service ;;
    reset)
        check_prefixes
        # The steps run in a subshell, whose exit is how fail ends them without ending the restore.
        if ! (
            stop_service
            unlink_prefixes
            migrate
            start_service
        ); then
            if (start_service); then
                restored="the service is back at $BENCH_NODE_DESIRED_COUNT tasks"
            else
                restored="the service could not be restored and may be at zero tasks: run 'bench-cluster.sh start'"
            fi
            fail "the reset did not complete (see the failed step above); $restored; the keys may be unlinked and migrate not run, so the Backend may be mid-reset and a started service is not a reset one"
        fi
        ;;
    up)
        # A node task reserves its host whole, so a running service leaves the migrate task nowhere to be placed —
        # and after an apply the service's tasks are on the old task definition anyway.
        stop_service
        migrate
        start_service
        ;;
esac
