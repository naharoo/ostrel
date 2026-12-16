#!/usr/bin/env sh
# Acceptance of the example manifests on a real cluster: starts a `kind` cluster, applies deploy/examples/ with the
# release image of this checkout, and from outside the cluster has a Responder serve an op and a caller call it
# through three nodes, then restarts every node while a stream of calls runs and checks that none is lost.
#
# Needs: docker, kind, kubectl; the image `ostrel:<version>` from `just image`; the helper binaries of
# `just kind-helpers`. Every wait is a bounded poll of a condition. The cluster, the containers and the temporary
# directory are removed on every way out; nothing else on the machine is touched, and the current kube context is
# neither read nor changed: the kubeconfig is a file of this run.
# Environment: EXAMPLES_DIR names a copy of deploy/examples/ to apply instead; KIND_NODE_IMAGE the node image.
set -eu

cd "$(dirname "$0")/.."

version=$(scripts/workspace-version.sh)
examples=${EXAMPLES_DIR:-deploy/examples}
node_image=${KIND_NODE_IMAGE:-kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed}
local_image=${IMAGE:-ostrel:$version}
release_image=$(sed -n 's/^ *image: \(ghcr.io\/[^ ]*\)$/\1/p' "$examples/40-node.yaml" | head -n 1)
helpers=${HELPERS_DIR:-dist/kind}
rollout_within=${ROLLOUT_WITHIN:-180}
cluster="ostrel-acceptance-$$"
network=kind
control_plane="$cluster-control-plane"
data_port=30700
control_port=30790
client_id=example-app
admin_id=example-admin
secret=example-secret
responder="$cluster-responder"
caller="$cluster-caller"

fail() { echo "kind-acceptance: $*" >&2; exit 1; }
say() { echo "kind-acceptance: $*"; }

for tool in docker kind kubectl; do
    command -v "$tool" >/dev/null 2>&1 || fail "$tool is not installed"
done
[ -n "$release_image" ] || fail "$examples/40-node.yaml names no ghcr.io image"
docker image inspect "$local_image" >/dev/null 2>&1 || fail "the image $local_image does not exist: run just image first"
for helper in ostrel-e2e-kind-caller ostrel-e2e-responder; do
    [ -x "$helpers/$helper" ] || fail "$helpers/$helper does not exist: run just kind-helpers first"
done

workdir=$(mktemp -d)
kubeconfig=$workdir/kubeconfig
created=""

k() { kubectl --kubeconfig "$kubeconfig" "$@"; }

diagnose() {
    [ -n "$created" ] || return 0
    echo "kind-acceptance: the state of the cluster:" >&2
    k -n ostrel get pods,jobs,pdb -o wide >&2 || true
    k -n ostrel get events --sort-by=.lastTimestamp 2>&1 | tail -n 25 >&2 || true
    for pod in $(k -n ostrel get pods -o name 2>/dev/null); do
        echo "--- logs of $pod" >&2
        k -n ostrel logs "$pod" --all-containers --tail=20 >&2 || true
    done
    for name in "$responder" "$caller"; do
        docker inspect "$name" >/dev/null 2>&1 && { echo "--- logs of $name" >&2; docker logs --tail 20 "$name" >&2; }
    done
    return 0
}

cleanup() {
    status=$?
    trap '' EXIT INT TERM HUP
    [ "$status" -eq 0 ] || diagnose
    docker rm -f "$responder" "$caller" >/dev/null 2>&1 || true
    [ -z "$created" ] || kind delete cluster --name "$cluster" >/dev/null 2>&1 || true
    rm -rf "$workdir"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

# A helper runs as a container of the release image on the network the cluster's node is on, with the helper
# binary mounted as the entry point, so that it reaches the NodePorts by the name of the node.
helper() {
    binary=$1; shift
    docker run --rm --network "$network" -v "$PWD/$helpers/$binary:/helper:ro" --entrypoint /helper "$local_image" "$@"
}
helper_detached() {
    name=$1; binary=$2; shift 2
    docker run -d --name "$name" --network "$network" -v "$PWD/$helpers/$binary:/helper:ro" --entrypoint /helper "$local_image" "$@" >/dev/null
}
caller_args="--endpoint http://$control_plane:$data_port --control http://$control_plane:$control_port --client-id"

# Waits up to $1 seconds for a command to succeed, polling every 0.5 s.
poll() {
    limit=$(($1 * 2)); shift
    tries=0
    until "$@"; do
        tries=$((tries + 1))
        [ "$tries" -lt "$limit" ] || return 1
        sleep 0.5
    done
}

say "kind $(kind version | cut -d' ' -f2), node image $node_image"
say "creating the cluster $cluster"
created=yes
kind create cluster --name "$cluster" --kubeconfig "$kubeconfig" --image "$node_image" --wait 120s >/dev/null 2>&1 \
    || fail "the cluster could not be created"
k version 2>/dev/null | sed -n 's/^Server Version: /kind-acceptance: server /p'

docker tag "$local_image" "$release_image"
kind load docker-image "$release_image" --name "$cluster" >/dev/null 2>&1 || fail "the image $release_image could not be loaded into the cluster"

wait_rollout() {
    deployment=$1
    if ! k -n ostrel rollout status "deployment/$deployment" --timeout "${rollout_within}s" >"$workdir/rollout.txt" 2>&1; then
        cat "$workdir/rollout.txt" >&2
        echo "kind-acceptance: the rollout of deployment/$deployment did not complete within ${rollout_within}s; the probes say:" >&2
        k -n ostrel get events 2>&1 | grep -i "probe failed\|Back-off\|Failed" | tail -n 5 >&2 || true
        fail "deployment/$deployment is not ready"
    fi
}

for manifest in "$examples"/*.yaml; do
    name=$(basename "$manifest")
    say "applying $name"
    k apply -f "$manifest" >/dev/null
    case "$name" in
        00-*)
            keys=$(docker run --rm "$local_image" keygen --kind signing --alg ES256)
            k -n ostrel create secret generic ostrel-secrets \
                --from-literal=OSTREL_SIGNING_KEYS="$keys" \
                --from-literal=OSTREL_REDIS_URL=redis://ostrel-redis.ostrel.svc:6379 >/dev/null
            ;;
        10-*) wait_rollout ostrel-redis ;;
        30-*)
            k -n ostrel wait --for=condition=complete job/ostrel-migrate --timeout "${rollout_within}s" >/dev/null 2>&1 \
                || { k -n ostrel logs job/ostrel-migrate >&2 || true; fail "the migrate job did not complete within ${rollout_within}s"; }
            ;;
        40-*) wait_rollout ostrel ;;
    esac
done

k apply -f - >/dev/null <<YAML
apiVersion: v1
kind: Service
metadata:
  name: ostrel-acceptance-ports
  namespace: ostrel
spec:
  type: NodePort
  selector: { app.kubernetes.io/name: ostrel }
  ports:
    - { name: grpc, port: 7700, targetPort: 7700, nodePort: $data_port }
    - { name: control, port: 7790, targetPort: 7790, nodePort: $control_port }
YAML

say "waiting for the nodes to list themselves"
# shellcheck disable=SC2086
helper ostrel-e2e-kind-caller nodes $caller_args "$admin_id" --secret "$secret" --nodes 3 \
    || fail "the cluster does not list 3 nodes alive"

say "pushing the contracts"
# shellcheck disable=SC2086
helper ostrel-e2e-kind-caller push $caller_args "$admin_id" --secret "$secret" \
    || fail "the contracts were not pushed"

say "starting a Responder outside the cluster"
helper_detached "$responder" ostrel-e2e-responder \
    --endpoint "http://$control_plane:$data_port" --client-id "$client_id" --secret "$secret" \
    --group warehouse --capacity 4 --drain-timeout-ms 5000
responder_ready() {
    docker logs "$responder" 2>&1 | grep -qx ready \
        || { [ "$(docker inspect --format '{{.State.Running}}' "$responder")" = "true" ] || fail "the Responder exited: $(docker logs "$responder" 2>&1 | tail -n 3)"; return 1; }
}
poll 60 responder_ready || fail "the Responder was not ready within 60s"

say "calling through the nodes with 12 clients"
# shellcheck disable=SC2086
helper ostrel-e2e-kind-caller call $caller_args "$client_id" --secret "$secret" >"$workdir/calls.txt" 2>"$workdir/calls.err" \
    || { cat "$workdir/calls.err" >&2; fail "the call was not answered: $(tail -n 1 "$workdir/calls.err")"; }
answered=$(grep -c ': invoice ' "$workdir/calls.txt" || true)
[ "$answered" -eq 12 ] || fail "$answered of 12 calls were answered"
say "12 of 12 calls answered"

say "streaming calls while every node is restarted"
# shellcheck disable=SC2086
helper_detached "$caller" ostrel-e2e-kind-caller stream $caller_args "$client_id" --secret "$secret"
caller_says() { docker logs "$caller" 2>&1 | grep -q "$1"; }
caller_alive() { [ "$(docker inspect --format '{{.State.Running}}' "$caller")" = "true" ] || fail "the call stream ended: $(docker logs "$caller" 2>&1 | tail -n 2)"; }
latest_progress() { docker logs "$caller" 2>&1 | sed -n 's/^answered \([0-9]*\)$/\1/p' | tail -n 1; }
poll 60 caller_says streaming || fail "the call stream did not start within 60s"
before=$(latest_progress)

k -n ostrel rollout restart deployment/ostrel >/dev/null
wait_rollout ostrel
caller_alive
k -n ostrel get pdb ostrel --no-headers 2>/dev/null | sed 's/^/kind-acceptance: pdb /'

calls_flow_past_the_rollout() {
    caller_alive
    now=$(latest_progress)
    [ -n "$now" ] && [ "$now" -gt "$after" ]
}
after=$(latest_progress)
after=${after:-0}
poll 60 calls_flow_past_the_rollout || fail "no call was answered after the rollout (answered ${after:-0})"

docker kill --signal TERM "$caller" >/dev/null
caller_stopped() { [ "$(docker inspect --format '{{.State.Running}}' "$caller")" = "false" ]; }
poll 30 caller_stopped || fail "the call stream did not stop within 30s of SIGTERM"
stopped=$(docker inspect --format '{{.State.ExitCode}}' "$caller")
[ "$stopped" = "0" ] || fail "the call stream lost a call: $(docker logs "$caller" 2>&1 | tail -n 1)"
summary=$(docker logs "$caller" 2>&1 | sed -n 's/^answered \([0-9]* in total, [0-9]* repeated\)$/\1/p' | tail -n 1)
say "unary calls across the restart of all nodes, none lost: $summary (${before:-0} answered before it began)"

# shellcheck disable=SC2086
helper ostrel-e2e-kind-caller nodes $caller_args "$admin_id" --secret "$secret" --nodes 3 \
    || fail "the cluster does not list 3 nodes alive after the restart"
say "passed"
