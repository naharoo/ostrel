#!/usr/bin/env sh
# The maintainer's and the agent's entry points to the bench environment, which `just bench-aws-*` call:
#
#   bench-aws.sh secrets [tag]  draws the client secrets and the signing keys here, with the released image, and writes
#                               the gitignored secrets.auto.tfvars. Changes nothing in AWS. Refuses to overwrite.
#   bench-aws.sh up             tofu apply (the maintainer confirms it), then the migrate task and the service's three tasks
#   bench-aws.sh migrate        the migrate task alone
#   bench-aws.sh down           tofu destroy (the maintainer confirms it), then removes the ssh config, whose
#                               instance died with the environment
#   bench-aws.sh ssh            writes ssh_config, with an ephemeral key, for the bench host over Session Manager
#   bench-aws.sh sync           rsyncs the working tree and a revision file to the bench host
#   bench-aws.sh pull           rsyncs the bench host's results into bench-results/
#
# `up` and `down` are the maintainer's: an agent never applies or destroys. `ssh`, `sync` and `pull` run under the
# agent's role, which the AWS_PROFILE of the shell names. Nothing here names an account, a profile or an address.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
project=$(cd "$here/.." && pwd)
root=$(cd "$project/../../.." && pwd)
ssh_config=$project/ssh_config
ssh_key=${BENCH_SSH_KEY:-$HOME/.ssh/ostrel-bench-ephemeral}

fail() {
    echo "bench-aws: $*" >&2
    exit 1
}

# The environment of bench-cluster.sh, from what the project outputs: one quoted export for each name.
export_environment() {
    tofu -chdir="$project" output -json bench_host_environment | python3 -I -c '
import json, shlex, sys
for name, value in sorted(json.load(sys.stdin).items()):
    print("export %s=%s" % (name, shlex.quote(str(value))))
'
}

output() {
    tofu -chdir="$project" output -raw "$1"
}

# A value as an HCL string literal: JSON's escapes, and the two sequences HCL would read as the start of a template.
# shellcheck disable=SC2016 # the program is python's, and `${` in it is text
hcl_string() {
    printf '%s' "$1" | python3 -I -c 'import json,sys; print(json.dumps(sys.stdin.read().strip()).replace("${", "$${").replace("%{", "%%{"))'
}

secrets() {
    tag=${1:-0.1.0}
    image=ghcr.io/naharoo/ostrel:$tag
    out=$project/secrets.auto.tfvars
    [ ! -e "$out" ] || fail "$out exists, and drawing the secrets again would change them under a live environment: remove it on purpose first"
    command -v docker > /dev/null 2>&1 || fail "docker is needed to run $image, which makes the keys and the hashes"
    keys=$(docker run --rm "$image" keygen --kind signing --alg ES256) || fail "could not run $image to make the signing keys"
    client_secret=$(openssl rand -hex 24) || fail "could not draw a client secret"
    admin_secret=$(openssl rand -hex 24) || fail "could not draw a client secret"
    client_hash=$(printf '%s\n' "$client_secret" | docker run -i --rm "$image" secret hash) || fail "could not hash a client secret with $image"
    admin_hash=$(printf '%s\n' "$admin_secret" | docker run -i --rm "$image" secret hash) || fail "could not hash a client secret with $image"
    umask 077
    {
        printf 'signing_keys             = %s\n' "$(hcl_string "$keys")"
        printf 'client_secret            = "%s"\n' "$client_secret"
        printf 'client_secret_hash       = %s\n' "$(hcl_string "$client_hash")"
        printf 'admin_client_secret      = "%s"\n' "$admin_secret"
        printf 'admin_client_secret_hash = %s\n' "$(hcl_string "$admin_hash")"
    } > "$out"
    echo "bench-aws: wrote $out (mode 600, gitignored); nothing was sent to AWS"
}

ssh_setup() {
    instance=$(output bench_host_instance_id) || fail "no bench host: has the environment been applied?"
    region=$(output region) || fail "the region is not an output of the project"
    mkdir -p "$(dirname "$ssh_key")"
    if [ -e "$ssh_key" ] || [ -e "$ssh_key.pub" ]; then
        grep -q ' ostrel-bench-ephemeral$' "$ssh_key.pub" 2> /dev/null \
            || fail "$ssh_key exists and this script did not make it: set BENCH_SSH_KEY to a path of its own, or remove the key on purpose"
    fi
    rm -f "$ssh_key" "$ssh_key.pub"
    ssh-keygen -q -t ed25519 -N "" -C ostrel-bench-ephemeral -f "$ssh_key"
    umask 077
    cat > "$ssh_config" << EOF
Host ostrel-bench
    HostName $instance
    User ec2-user
    IdentityFile $ssh_key
    IdentitiesOnly yes
    StrictHostKeyChecking accept-new
    UserKnownHostsFile $HOME/.ssh/ostrel-bench-known-hosts
    ProxyCommand sh -c "aws ec2-instance-connect send-ssh-public-key --region $region --instance-id %h --instance-os-user ec2-user --ssh-public-key file://$ssh_key.pub > /dev/null && aws ssm start-session --region $region --target %h --document-name AWS-StartSSHSession --parameters portNumber=%p"
EOF
    echo "bench-aws: wrote $ssh_config; the key is pushed to the host for 60 seconds at each connection: ssh -F $ssh_config ostrel-bench"
}

# The Backend switches and the cloud-init changes of the runbook replace the bench host, and a config written before
# that points at a dead instance: the config counts as current only when its HostName is the instance the state names.
current_ssh_config() {
    [ -f "$ssh_config" ] || return 1
    instance=$(output bench_host_instance_id) || fail "no bench host: has the environment been applied?"
    grep -q "^    HostName $instance\$" "$ssh_config"
}

# The host is sent the files git tracks and a revision file, and nothing else: an untracked file of the tree may hold a
# passphrase, a secret or the notes of an agent. A file deleted from git stays on the host until it is removed there.
sync_tracked() {
    list=$(mktemp)
    trap 'rm -f "$list" "$root/.bench-revision"' EXIT INT TERM
    revision=$(git -C "$root" rev-parse HEAD)
    dirty=$(git -C "$root" status --porcelain | wc -l | tr -d ' ')
    printf '%s\ndirty files: %s\n' "$revision" "$dirty" > "$root/.bench-revision"
    {
        git -C "$root" ls-files -z
        printf '.bench-revision\0'
    } > "$list"
    rsync -az --files-from="$list" --from0 -e "ssh -F $ssh_config" "$root/" ostrel-bench:ostrel/
}

case "${1:-}" in
    secrets) secrets "${2:-}" ;;
    up)
        tofu -chdir="$project" apply
        eval "$(export_environment)"
        # Only the bench host's subnet reaches the database, so the role bootstrap runs there, once cloud-init has
        # written the script it runs.
        if [ "${BENCH_BACKEND:-}" = postgres ]; then
            current_ssh_config || ssh_setup
            ssh -F "$ssh_config" ostrel-bench 'cloud-init status --wait > /dev/null && /usr/local/bin/bench-cluster bootstrap' \
                || fail "the bootstrap on the bench host, or the cloud-init before it, failed; once the cause is fixed, run just bench-aws-up again: the migrate task and the service must follow the bootstrap"
        fi
        "$here/bench-cluster.sh" up
        ;;
    migrate)
        eval "$(export_environment)"
        "$here/bench-cluster.sh" migrate
        ;;
    down)
        tofu -chdir="$project" destroy
        rm -f "$ssh_config"
        ;;
    ssh) ssh_setup ;;
    sync)
        [ -f "$ssh_config" ] || fail "run bench-aws.sh ssh first"
        sync_tracked
        ;;
    pull)
        [ -f "$ssh_config" ] || fail "run bench-aws.sh ssh first"
        mkdir -p "$root/bench-results"
        rsync -az -e "ssh -F $ssh_config" ostrel-bench:bench-results/ "$root/bench-results/"
        ;;
    *)
        echo "usage: bench-aws.sh secrets [tag] | up | migrate | down | ssh | sync | pull" >&2
        exit 2
        ;;
esac
