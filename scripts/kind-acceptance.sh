#!/usr/bin/env sh
# Acceptance of the example manifests on a real cluster: starts a `kind` cluster, applies deploy/examples/ with the
# release image of this checkout, and from outside the cluster has a Responder serve an op and callers call it
# until every one of the three nodes has admitted a call, then restarts every node while a stream of calls runs and
# checks that calls were answered while it ran and that none is lost.
#
# Needs: docker, kind, kubectl; the image `ostrel:<version>` from `just image`; the helper binaries of
# `just kind-helpers`. Every wait is a bounded poll of a condition. The cluster, the containers and the temporary
# directory are removed on every way out, and so is the tag the script gave the local image; nothing else on the
# machine is touched, and the current kube context is neither read nor changed: the kubeconfig is a file of this
# run. The client secret of the two example clients is made fresh for each run and only its hash is applied, in a
# copy of the examples; the published hash of the examples is never the one a node under test checks. `kubectl` must
# be within one minor version of the node image, the skew Kubernetes supports, which the script checks. The restart
# of the nodes also fails the run when the kubelet reports a failed preStop hook.
# Environment: EXAMPLES_DIR names a copy of deploy/examples/ to apply instead; KIND_NODE_IMAGE the node image;
# ROLLOUT_FLOOR the calls that must be answered while the nodes restart; CAPTURE=1 records the packets and the
# connection tracking of the kind node while the nodes restart, into capture/ of the working directory.
set -eu

cd "$(dirname "$0")/.."

version=$(scripts/workspace-version.sh)
examples=${EXAMPLES_DIR:-deploy/examples}
node_image=${KIND_NODE_IMAGE:-kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed}
local_image=${IMAGE:-ostrel:$version}
release_image=$(sed -n 's/^ *image: \(ghcr.io\/[^ ]*\)$/\1/p' "$examples/40-node.yaml" | head -n 1)
helpers=${HELPERS_DIR:-dist/kind}
rollout_within=${ROLLOUT_WITHIN:-180}
rollout_floor=${ROLLOUT_FLOOR:-100}
spread_rounds=${SPREAD_ROUNDS:-10}
cluster="ostrel-acceptance-$$"
network=kind
control_plane="$cluster-control-plane"
data_port=30700
control_port=30790
client_id=example-app
admin_id=example-admin
secret=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
responder="$cluster-responder"
caller="$cluster-caller"
capturer="$cluster-capture"
netshoot=nicolaka/netshoot:v0.17@sha256:7c6d613e96cbd29bc74f2d1d35035eeb2ec5e7b1cfbbc3277bd697bc3db7b40a

fail() { echo "kind-acceptance: $*" >&2; exit 1; }
say() { echo "kind-acceptance: $*"; }

for tool in docker kind kubectl; do
    command -v "$tool" >/dev/null 2>&1 || fail "$tool is not installed"
done
node_minor=$(echo "$node_image" | sed -n 's/^kindest\/node:v[0-9]*\.\([0-9]*\)\..*/\1/p')
client_minor=$(kubectl version --client 2>/dev/null | sed -n 's/^Client Version: v[0-9]*\.\([0-9]*\)\..*/\1/p')
[ -n "$node_minor" ] || fail "the node image $node_image names no Kubernetes version"
[ -n "$client_minor" ] || fail "the version of kubectl could not be read"
skew=$((node_minor - client_minor))
[ "${skew#-}" -le 1 ] || fail "kubectl is of minor version 1.$client_minor and the node image of 1.$node_minor: use a kubectl within one minor version of the node image"
[ -n "$release_image" ] || fail "$examples/40-node.yaml names no ghcr.io image"
docker image inspect "$local_image" >/dev/null 2>&1 || fail "the image $local_image does not exist: run just image first"
for helper in ostrel-e2e-kind-caller ostrel-e2e-responder; do
    [ -x "$helpers/$helper" ] || fail "$helpers/$helper does not exist: run just kind-helpers first"
done

workdir=""
kubeconfig=""
created=""
tagged=""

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
    docker rm -f "$responder" "$caller" "$capturer" >/dev/null 2>&1 || true
    [ -z "$created" ] || kind delete cluster --name "$cluster" --kubeconfig "$kubeconfig" >/dev/null 2>&1 || true
    [ -z "$tagged" ] || docker rmi "$release_image" >/dev/null 2>&1 || true
    [ -z "$workdir" ] || rm -rf "$workdir"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

workdir=$(mktemp -d)
kubeconfig=$workdir/kubeconfig
# The examples as applied: a copy whose two clients have the secret of this run.
applied=$workdir/examples
cp -R "$examples" "$applied"
secret_hash=$(printf '%s\n' "$secret" | docker run --rm -i "$local_image" secret hash) || fail "the secret could not be hashed"
[ "$(grep -c 'hash: "[$]argon2id' "$applied/20-configmap.yaml")" = 2 ] || fail "$examples/20-configmap.yaml does not hold the two client secret hashes this script replaces"
sed "s|hash: \"\$argon2id[^\"]*\"|hash: \"$secret_hash\"|" "$applied/20-configmap.yaml" > "$applied/20-configmap.yaml.new"
mv "$applied/20-configmap.yaml.new" "$applied/20-configmap.yaml"
[ "$(grep -cF "$secret_hash" "$applied/20-configmap.yaml")" = 2 ] || fail "the hash of this run is not in the config map"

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

if docker image inspect "$release_image" >/dev/null 2>&1; then
    [ "$(docker image inspect --format '{{.Id}}' "$release_image")" = "$(docker image inspect --format '{{.Id}}' "$local_image")" ] \
        || fail "the tag $release_image is on this machine and is not the image $local_image: remove it, this script does not replace an image it did not tag"
else
    docker tag "$local_image" "$release_image"
    tagged=yes
fi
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

for manifest in "$applied"/*.yaml; do
    name=$(basename "$manifest")
    say "applying $name"
    k apply -f "$manifest" >/dev/null
    case "$name" in
        00-*)
            keys=$(docker run --rm "$local_image" keygen --kind signing --alg ES256)
            cookie_key=$(head -c 48 /dev/urandom | base64)
            k -n ostrel create secret generic ostrel-secrets \
                --from-literal=OSTREL_SIGNING_KEYS="$keys" \
                --from-literal=OSTREL_REDIS_URL=redis://ostrel-redis.ostrel.svc:6379 \
                --from-literal=OSTREL_COOKIE_KEY="$cookie_key" \
                --from-literal=OSTREL_UI_CLIENT_SECRET=kind-acceptance-has-no-ui-login >/dev/null
            ;;
        10-*) wait_rollout ostrel-redis ;;
        30-*)
            k -n ostrel wait --for=condition=complete job/ostrel-migrate --timeout "${rollout_within}s" >/dev/null 2>&1 \
                || { k -n ostrel logs job/ostrel-migrate >&2 || true; fail "the migrate job did not complete within ${rollout_within}s"; }
            ;;
        40-*)
            # The autoscaler of the examples reads the metrics API, which a kind cluster does not have, so it never raises a
            # Deployment that names no count above one node.
            k -n ostrel scale deployment/ostrel --replicas 3 >/dev/null
            wait_rollout ostrel
            ;;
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

# The calls a node admitted, read from its own metrics through the API server's proxy.
admitted_by() {
    k get --raw "/api/v1/namespaces/ostrel/pods/$1:9090/proxy/metrics" 2>/dev/null \
        | awk '/^ostrel_admission_duration_seconds_count[{ ]/ { sum += $NF } END { print sum + 0 }'
}
nodes_that_admitted() {
    admitting=0
    pods=$(k -n ostrel get pods -l app.kubernetes.io/name=ostrel -o name | sed 's#^pod/##')
    for pod in $pods; do
        [ "$(admitted_by "$pod")" -gt 0 ] && admitting=$((admitting + 1))
    done
    echo "$admitting of $(echo "$pods" | wc -w | tr -d ' ')"
}

say "calling through the nodes, 12 clients a round, until every node has admitted a call"
round=0
until [ "$(nodes_that_admitted)" = "3 of 3" ]; do
    round=$((round + 1))
    [ "$round" -le "$spread_rounds" ] || fail "after $spread_rounds rounds of 12 clients only $(nodes_that_admitted) nodes had admitted a call"
    # shellcheck disable=SC2086
    helper ostrel-e2e-kind-caller call $caller_args "$client_id" --secret "$secret" >"$workdir/calls.txt" 2>"$workdir/calls.err" \
        || { cat "$workdir/calls.err" >&2; fail "the call was not answered: $(tail -n 1 "$workdir/calls.err")"; }
    answered=$(grep -c ': invoice ' "$workdir/calls.txt" || true)
    [ "$answered" -eq 12 ] || fail "$answered of 12 calls were answered"
    say "round $round: 12 of 12 calls answered, nodes that admitted a call: $(nodes_that_admitted)"
done

say "streaming calls while every node is restarted"
# shellcheck disable=SC2086
helper_detached "$caller" ostrel-e2e-kind-caller stream $caller_args "$client_id" --secret "$secret"
caller_says() { docker logs "$caller" 2>&1 | grep -q "$1"; }
caller_alive() { [ "$(docker inspect --format '{{.State.Running}}' "$caller")" = "true" ] || fail "the call stream ended: $(docker logs "$caller" 2>&1 | tail -n 2)"; }
latest_progress() { docker logs "$caller" 2>&1 | sed -n 's/^answered \([0-9]*\)$/\1/p' | tail -n 1; }
poll 60 caller_says streaming || fail "the call stream did not start within 60s"
before=$(latest_progress)

if [ "${CAPTURE:-}" = 1 ]; then
    # In the network namespace of the kind node, where the NodePort's rules and the connection tracking are: the
    # packets of the two ports and every event of the tracking of the data port's connections.
    mkdir -p capture
    docker run -d --name "$capturer" --network "container:$control_plane" --cap-add NET_ADMIN --cap-add NET_RAW \
        -v "$PWD/capture:/capture" "$netshoot" sh -c \
        'tcpdump -U -i any -nn -w /capture/nodeport.pcap "tcp port 30700 or tcp port 7700" & conntrack -E -p tcp > /capture/conntrack.log 2>&1; wait' >/dev/null \
        || fail "the capture could not be started"
    say "capturing into capture/"
fi
k -n ostrel rollout restart deployment/ostrel >/dev/null
wait_rollout ostrel
failed_prestops=$(k -n ostrel get events --field-selector reason=FailedPreStopHook --no-headers 2>"$workdir/prestop-events.err") \
    || fail "the events of the preStop hooks could not be read: $(cat "$workdir/prestop-events.err")"
[ -z "$failed_prestops" ] || fail "the kubelet could not run the preStop hook of a node:
$failed_prestops"
caller_alive
k -n ostrel get pdb ostrel --no-headers 2>/dev/null | sed 's/^/kind-acceptance: pdb /'

before=${before:-0}
after=$(latest_progress)
after=${after:-0}
[ $((after - before)) -ge "$rollout_floor" ] \
    || fail "only $((after - before)) calls were answered while the nodes restarted (from $before to $after answered), fewer than the $rollout_floor the run requires"
calls_flow_past_the_rollout() {
    caller_alive
    now=$(latest_progress)
    [ -n "$now" ] && [ "$now" -gt "$after" ]
}
poll 60 calls_flow_past_the_rollout || fail "no call was answered after the rollout (answered $after)"

docker kill --signal TERM "$caller" >/dev/null
caller_stopped() { [ "$(docker inspect --format '{{.State.Running}}' "$caller")" = "false" ]; }
poll 30 caller_stopped || fail "the call stream did not stop within 30s of SIGTERM"
stopped=$(docker inspect --format '{{.State.ExitCode}}' "$caller")
[ "$stopped" = "0" ] || fail "the call stream lost a call: $(docker logs "$caller" 2>&1 | tail -n 1)"
summary=$(docker logs "$caller" 2>&1 | sed -n 's/^answered \([0-9]* in total, [0-9]* repeated\)$/\1/p' | tail -n 1)
say "unary calls across the restart of all nodes, none lost: $summary ($((after - before)) answered while the nodes restarted, $before before it began)"

# shellcheck disable=SC2086
helper ostrel-e2e-kind-caller nodes $caller_args "$admin_id" --secret "$secret" --nodes 3 \
    || fail "the cluster does not list 3 nodes alive after the restart"
say "passed"
