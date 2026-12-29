#!/usr/bin/env sh
# Moves the nodes of the bench environment: down, their Backend state cleared, migrated, and back up.
#
#   bench-cluster.sh stop          the service to zero tasks, and each task it had stopped
#   bench-cluster.sh unlink        (redis) every key under each prefix of BENCH_UNLINK_PREFIXES, as bench-admin, on
#                                  every shard: the first by BENCH_ADMIN_URL_SECRET, the others by the secrets of
#                                  BENCH_ADMIN_SHARD_URL_SECRETS
#   bench-cluster.sh drop-schemas  (postgres) every schema under each prefix of BENCH_DROP_SCHEMA_PREFIXES, as the
#                                  admin role, and the nodes' schema recreated empty, owned by the serving role
#   bench-cluster.sh bootstrap     (postgres) the serving and runner roles, their grants, pg_stat_statements and the
#                                  nodes' schema, idempotently, as the admin role
#   bench-cluster.sh migrate       the migrate task, run once, which must exit 0
#   bench-cluster.sh start         the service to BENCH_NODE_DESIRED_COUNT tasks, stable
#   bench-cluster.sh reset         stop, unlink or drop-schemas, migrate, start: what the remote rig runs before each
#                                  benchmark
#   bench-cluster.sh up            stop, migrate, start: what `just bench-aws-up` runs after an apply (on postgres it
#                                  runs bootstrap on the bench host first: only the host's subnet reaches the database)
#
# Every task of a restarted service is a new task with a new address: the Cloud Map name answers with other
# addresses afterwards, so whatever resolved it before a reset must resolve it again. A step that fails ends the script
# with status 1 and no later step runs; the nodes are then left as that step left them. The exception is reset, which
# takes the service back to its count when one of its own steps fails, so that a failure does not strand the fleet at
# zero tasks; it still ends with status 1, because a restored service is not a completed reset.
#
# The environment names the cluster and what it holds; none of it is a secret. The Backend URLs are read from
# Secrets Manager when a step needs them, handed to the harness or to psql in the environment, and never printed:
# a URL or a password on a command line would sit in every process listing.
set -eu

fail() {
    echo "bench-cluster: $*" >&2
    exit 1
}

usage() {
    echo "usage: bench-cluster.sh stop | unlink | drop-schemas | bootstrap | migrate | start | reset | up" >&2
    exit 2
}

command_name=${1:-}
case "$command_name" in
    stop | unlink | drop-schemas | bootstrap | migrate | start | reset | up) ;;
    *) usage ;;
esac

for name in BENCH_REGION BENCH_CLUSTER BENCH_SERVICE BENCH_MIGRATE_FAMILY BENCH_SUBNET_ID BENCH_SECURITY_GROUP_ID \
    BENCH_NODE_DESIRED_COUNT BENCH_BACKEND BENCH_ADMIN_URL_SECRET; do
    [ -n "$(printenv "$name" || true)" ] || fail "$name is not set"
done
case "$BENCH_BACKEND" in
    redis)
        [ -n "$(printenv BENCH_UNLINK_PREFIXES || true)" ] || fail "BENCH_UNLINK_PREFIXES is not set"
        ;;
    postgres)
        for name in BENCH_DROP_SCHEMA_PREFIXES BENCH_NODE_SCHEMA BENCH_NODE_ROLE BENCH_NODE_URL_SECRET BENCH_RUNNER_URL_SECRET; do
            [ -n "$(printenv "$name" || true)" ] || fail "$name is not set"
        done
        ;;
    *) fail "BENCH_BACKEND is '$BENCH_BACKEND', and this script moves a redis or a postgres Backend" ;;
esac

on_backend() { # refuses a command of the other Backend before anything runs
    [ "$BENCH_BACKEND" = "$1" ] || fail "the Backend is $BENCH_BACKEND: $2"
}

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

read_secret() {
    aws secretsmanager get-secret-value --region "$BENCH_REGION" --secret-id "$1" --query SecretString --output text
}

# Every shard is cleared: the first by BENCH_ADMIN_URL_SECRET, each further one by its own secret of
# BENCH_ADMIN_SHARD_URL_SECRETS, in the order of the shards. A reset that left one shard's keys behind would hand the
# next benchmark the state of the last.
unlink_prefixes() {
    set -f
    # shellcheck disable=SC2086 # the list is split on whitespace on purpose, with globbing off
    for secret in "$BENCH_ADMIN_URL_SECRET" ${BENCH_ADMIN_SHARD_URL_SECRETS:-}; do
        OSTREL_BENCH_ADMIN_URL=$(read_secret "$secret") \
            || fail "the bench-admin URL could not be read from Secrets Manager ($secret)"
        export OSTREL_BENCH_ADMIN_URL
        # shellcheck disable=SC2086 # the list is split on whitespace on purpose, with globbing off
        for prefix in $BENCH_UNLINK_PREFIXES; do
            "${BENCH_HARNESS:-ostrel-bench}" unlink --backend-url-env OSTREL_BENCH_ADMIN_URL --key-prefix "$prefix" \
                || fail "the keys under '$prefix' could not be unlinked (the shard of $secret)"
        done
    done
    set +f
    unset OSTREL_BENCH_ADMIN_URL
}

# A schema name, a role name or the start of one: what this script may carry into SQL between double quotes.
is_identifier() {
    case "$1" in
        pg_*) return 1 ;;
        [a-z_]*) ;;
        *) return 1 ;;
    esac
    case "$1" in
        *[!a-z0-9_]*) return 1 ;;
    esac
    return 0
}

# As check_prefixes: an empty list is refused because it would reset nothing, and anything that is not the start of a
# schema name is refused before a node is touched.
check_schema_prefixes() {
    set -f
    count=0
    # shellcheck disable=SC2086 # the list is split on whitespace on purpose, with globbing off
    for prefix in $BENCH_DROP_SCHEMA_PREFIXES; do
        count=$((count + 1))
        is_identifier "$prefix" \
            || fail "the schema prefix '$prefix' is not the start of a schema name: lowercase letters, digits and underscores, beginning with a lowercase letter or an underscore, never pg_"
        [ "${#prefix}" -ge 3 ] \
            || fail "the schema prefix '$prefix' is shorter than three characters and would sweep schemas that are not the bench's"
    done
    set +f
    [ "$count" -gt 0 ] || fail "BENCH_DROP_SCHEMA_PREFIXES holds no prefix: nothing would be dropped"
    is_identifier "$BENCH_NODE_SCHEMA" || fail "BENCH_NODE_SCHEMA '$BENCH_NODE_SCHEMA' is not a schema name"
    is_identifier "$BENCH_NODE_ROLE" || fail "BENCH_NODE_ROLE '$BENCH_NODE_ROLE' is not a role name"
}

# Takes a postgres:// URL apart into parsed_user, parsed_password, parsed_host, parsed_port and parsed_database, and
# refuses in the name of $2 whatever the bootstrap could not carry into SQL between quotes.
parse_postgres_url() {
    case "$1" in
        postgres://*) rest=${1#postgres://} ;;
        postgresql://*) rest=${1#postgresql://} ;;
        *) fail "the secret $2 is not a postgres:// URL" ;;
    esac
    case "$rest" in
        *:*@*/*) ;;
        *) fail "the secret $2 is not a postgres://user:password@host/database URL" ;;
    esac
    userinfo=${rest%%@*}
    hostpart=${rest#*@}
    parsed_user=${userinfo%%:*}
    parsed_password=${userinfo#*:}
    hostport=${hostpart%%/*}
    parsed_database=${hostpart#*/}
    parsed_database=${parsed_database%%\?*}
    case "$hostport" in
        *:*)
            parsed_host=${hostport%%:*}
            parsed_port=${hostport#*:}
            ;;
        *)
            parsed_host=$hostport
            parsed_port=5432
            ;;
    esac
    for part in "$parsed_user" "$parsed_password" "$parsed_host" "$parsed_database"; do
        [ -n "$part" ] || fail "the secret $2 is missing a part of its URL"
    done
    is_identifier "$parsed_user" || fail "the secret $2 names a role this script cannot carry into SQL"
    is_identifier "$parsed_database" || fail "the secret $2 names a database this script cannot carry into SQL"
    case "$parsed_password" in
        *[!A-Za-z0-9._~-]*) fail "the secret $2 holds a password this script cannot carry into SQL" ;;
    esac
}

# psql connects through the environment: a URL on its command line would sit in every process listing. Whatever the
# URL asked, psql verifies the server and its name against the region's RDS truststore cloud-init installed, so libpq
# never falls back to plaintext and never trusts an impostor with the admin password.
export_connection() {
    export PGHOST="$parsed_host" PGPORT="$parsed_port" PGDATABASE="$parsed_database" PGUSER="$parsed_user" \
        PGPASSWORD="$parsed_password" PGSSLMODE=verify-full \
        PGSSLROOTCERT="/etc/pki/ca-trust/source/anchors/rds-$BENCH_REGION.pem"
}

admin_connection() {
    url=$(read_secret "$BENCH_ADMIN_URL_SECRET") || fail "the bench-admin URL could not be read from Secrets Manager"
    parse_postgres_url "$url" "$BENCH_ADMIN_URL_SECRET"
    export_connection
}

clear_connection() {
    unset PGHOST PGPORT PGDATABASE PGUSER PGPASSWORD PGSSLMODE PGSSLROOTCERT
}

run_sql() {
    psql -v ON_ERROR_STOP=1 --quiet --no-psqlrc
}

# Drops every schema under each prefix, and no other: never the server's own, however a prefix is miswritten. The
# nodes' schema comes back empty at once, owned by the serving role, so the migrate task only fills it (the serving
# role may not create schemas).
drop_schemas() {
    admin_connection
    set -f
    # shellcheck disable=SC2086 # the list is split on whitespace on purpose, with globbing off
    for prefix in $BENCH_DROP_SCHEMA_PREFIXES; do
        run_sql << SQL || fail "the schemas under '$prefix' could not be dropped"
DO \$\$
DECLARE dropped name;
BEGIN
  FOR dropped IN
    SELECT nspname FROM pg_namespace
    WHERE left(nspname, ${#prefix}) = '$prefix'
      AND nspname NOT IN ('public', 'information_schema') AND nspname NOT LIKE 'pg\_%'
  LOOP
    EXECUTE format('DROP SCHEMA %I CASCADE', dropped);
  END LOOP;
END
\$\$;
SQL
    done
    set +f
    run_sql << SQL || fail "the nodes' schema could not be recreated"
CREATE SCHEMA IF NOT EXISTS "$BENCH_NODE_SCHEMA" AUTHORIZATION "$BENCH_NODE_ROLE";
SQL
    clear_connection
}

# Makes what an apply cannot: the serving and runner roles with the passwords of their URLs, the memberships that let
# the admin drop what they own, the runner's right to create its prefixed schemas, pg_stat_statements and the nodes'
# schema. Idempotent: a role that exists has its password renewed. The passwords travel to the server on stdin and in
# PGPASSWORD, never on a command line.
mask_passwords() {
    sed "s/PASSWORD '[^']*'/PASSWORD '<masked>'/g; s/PASSWORD '[^']*\$/PASSWORD '<masked>/"
}

bootstrap_roles() {
    admin_url=$(read_secret "$BENCH_ADMIN_URL_SECRET") || fail "the bench-admin URL could not be read from Secrets Manager"
    node_url=$(read_secret "$BENCH_NODE_URL_SECRET") || fail "the nodes' URL could not be read from Secrets Manager"
    runner_url=$(read_secret "$BENCH_RUNNER_URL_SECRET") || fail "the bench-runner URL could not be read from Secrets Manager"
    parse_postgres_url "$node_url" "$BENCH_NODE_URL_SECRET"
    node_user=$parsed_user
    node_password=$parsed_password
    [ "$node_user" = "$BENCH_NODE_ROLE" ] \
        || fail "the nodes' URL names the role '$node_user' and the environment names '$BENCH_NODE_ROLE'"
    parse_postgres_url "$runner_url" "$BENCH_RUNNER_URL_SECRET"
    runner_user=$parsed_user
    runner_password=$parsed_password
    parse_postgres_url "$admin_url" "$BENCH_ADMIN_URL_SECRET"
    admin_role=$parsed_user
    admin_database=$parsed_database
    export_connection
    # On an error psql echoes the failing statement, which here holds the roles' passwords: its stderr is held back
    # and every PASSWORD clause in it is masked before anything reaches the terminal — a complete 'literal', and an
    # unterminated one left when psql's clipped LINE excerpt cuts the closing quote. The trap keeps an interrupt from
    # leaving the unmasked stderr behind.
    bootstrap_stderr=$(mktemp)
    trap 'rm -f "$bootstrap_stderr"' EXIT
    if ! run_sql 2> "$bootstrap_stderr" << SQL; then
DO \$\$
BEGIN
  IF EXISTS (SELECT FROM pg_roles WHERE rolname = '$node_user') THEN
    ALTER ROLE "$node_user" LOGIN PASSWORD '$node_password';
  ELSE
    CREATE ROLE "$node_user" LOGIN PASSWORD '$node_password';
  END IF;
END
\$\$;
DO \$\$
BEGIN
  IF EXISTS (SELECT FROM pg_roles WHERE rolname = '$runner_user') THEN
    ALTER ROLE "$runner_user" LOGIN PASSWORD '$runner_password';
  ELSE
    CREATE ROLE "$runner_user" LOGIN PASSWORD '$runner_password';
  END IF;
END
\$\$;
GRANT "$node_user" TO "$admin_role"; GRANT "$runner_user" TO "$admin_role";
GRANT CREATE ON DATABASE "$admin_database" TO "$runner_user";
REVOKE TEMPORARY ON DATABASE "$admin_database" FROM PUBLIC;
CREATE EXTENSION IF NOT EXISTS pg_stat_statements;
CREATE SCHEMA IF NOT EXISTS "$BENCH_NODE_SCHEMA" AUTHORIZATION "$BENCH_NODE_ROLE";
SELECT pg_stat_statements_reset();
SQL
        mask_passwords < "$bootstrap_stderr" >&2
        fail "the roles could not be bootstrapped"
    fi
    mask_passwords < "$bootstrap_stderr" >&2
    rm -f "$bootstrap_stderr"
    trap - EXIT
    clear_connection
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
        on_backend redis "a reset on postgres drops schemas; run drop-schemas"
        check_prefixes
        unlink_prefixes
        ;;
    drop-schemas)
        on_backend postgres "a reset on redis unlinks keys; run unlink"
        check_schema_prefixes
        drop_schemas
        ;;
    bootstrap)
        on_backend postgres "the users of a redis Backend come from the apply, and nothing is to bootstrap"
        check_schema_prefixes
        bootstrap_roles
        ;;
    migrate) migrate ;;
    start) start_service ;;
    reset)
        case "$BENCH_BACKEND" in
            redis)
                check_prefixes
                cleared="the keys may be unlinked"
                ;;
            postgres)
                check_schema_prefixes
                cleared="the schemas may be dropped"
                ;;
        esac
        # The steps run in a subshell, whose exit is how fail ends them without ending the restore.
        if ! (
            stop_service
            case "$BENCH_BACKEND" in
                redis) unlink_prefixes ;;
                postgres) drop_schemas ;;
            esac
            migrate
            start_service
        ); then
            if (start_service); then
                restored="the service is back at $BENCH_NODE_DESIRED_COUNT tasks"
            else
                restored="the service could not be restored and may be at zero tasks: run 'bench-cluster.sh start'"
            fi
            fail "the reset did not complete (see the failed step above); $restored; $cleared and migrate not run, so the Backend may be mid-reset and a started service is not a reset one"
        fi
        ;;
    up)
        # A node task reserves its host whole, so a running service leaves the migrate task nowhere to be placed —
        # and after an apply the service's tasks are on the old task definition anyway. On postgres the bootstrap
        # precedes this, on the bench host: only the host's subnet reaches the database, and migrate runs as the
        # serving role the bootstrap makes.
        stop_service
        migrate
        start_service
        ;;
esac
