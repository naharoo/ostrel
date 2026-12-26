#!/usr/bin/env sh
# Tests of bench-aws.sh's sync and ssh against a throwaway git repository, a stand-in `rsync` that records its
# arguments and the list of files it is given, and a stand-in `tofu`. Nothing here reaches a network, a credential or
# an account, and the real key and known-hosts paths are never touched: HOME and BENCH_SSH_KEY point into the sandbox.
# Usage: scripts/bench-aws_test.sh
set -u

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0
cases=0

repo=$work/repo
mkdir -p "$repo/deploy/bench/aws/scripts" "$work/bin" "$work/home/.ssh"
cp "$here/bench-aws.sh" "$repo/deploy/bench/aws/scripts/bench-aws.sh"
(
    cd "$repo" || exit 1
    git init -q
    echo tracked > a.txt
    mkdir -p crates/x
    echo tracked > crates/x/lib.rs
    echo tracked > deploy/bench/aws/main.tf
    git add -A
    git -c user.name=t -c user.email=t@example.invalid commit -q -m first
    echo secret > .envrc
    mkdir -p .brief
    echo notes > .brief/notes.md
    echo secret > deploy/bench/aws/secrets.auto.tfvars
    echo "Host ostrel-bench" > deploy/bench/aws/ssh_config
    echo change >> a.txt
) || exit 1

cat > "$work/bin/rsync" << 'FAKE'
#!/usr/bin/env sh
echo "rsync $*" >> "$FAKE_LOG"
for arg in "$@"; do
    case "$arg" in
        --files-from=*) tr '\0' '\n' < "${arg#--files-from=}" | sort >> "$FAKE_LOG.files" ;;
    esac
done
for arg; do
    source=${destination:-}
    destination=$arg
done
[ ! -f "$source.bench-revision" ] || cp "$source.bench-revision" "$FAKE_LOG.revision"
[ -z "${FAKE_RSYNC_FAILS:-}" ] || exit 23
exit 0
FAKE
cat > "$work/bin/tofu" << 'FAKE'
#!/usr/bin/env sh
echo "tofu $*" >> "$FAKE_LOG"
case "$*" in *"${FAKE_TOFU_FAILS:-}"*) [ -n "${FAKE_TOFU_FAILS:-}" ] && { echo "fake tofu failed on: $*" >&2; exit 1; } ;; esac
case "$*" in
    *"output -json bench_host_environment"*) printf '{"BENCH_BACKEND":"%s"}' "${FAKE_ENV_BACKEND:-redis}" ;;
    *bench_host_instance_id*) printf 'i-0123' ;;
    *region*) printf 'r-1' ;;
esac
FAKE
cat > "$work/bin/ssh" << 'FAKE'
#!/usr/bin/env sh
echo "ssh $*" >> "$FAKE_LOG"
[ -z "${FAKE_SSH_FAILS:-}" ] || exit 255
exit 0
FAKE
cat > "$repo/deploy/bench/aws/scripts/bench-cluster.sh" << 'FAKE'
#!/usr/bin/env sh
echo "bench-cluster $*" >> "$FAKE_LOG"
FAKE
chmod +x "$work/bin/rsync" "$work/bin/tofu" "$work/bin/ssh" "$repo/deploy/bench/aws/scripts/bench-cluster.sh"

run_script() { # NAME=value assignments, then the arguments of bench-aws.sh after a --
    : > "$work/log"
    : > "$work/log.files"
    rm -f "$work/log.revision"
    env_args=""
    while [ "$#" -gt 0 ] && [ "$1" != -- ]; do
        env_args="$env_args $1"
        shift
    done
    shift
    # shellcheck disable=SC2086 # the assignments are split on whitespace on purpose
    env -i PATH="$work/bin:/usr/bin:/bin" HOME="$work/home" BENCH_SSH_KEY="$work/home/.ssh/key" FAKE_LOG="$work/log" $env_args \
        sh "$repo/deploy/bench/aws/scripts/bench-aws.sh" "$@" > "$work/out" 2>&1
    status=$?
}

check() { # name, expected, actual
    cases=$((cases + 1))
    if [ "$2" != "$3" ]; then
        failures=$((failures + 1))
        printf 'FAIL %s\n--- expected\n%s\n--- actual\n%s\n--- what the script printed\n%s\n' "$1" "$2" "$3" "$(cat "$work/out")"
    fi
}

# --- sync sends the files git tracks and the revision file, and nothing else.
run_script -- sync
check "sync exits 0" 0 "$status"
check "sync sends the tracked files and the revision file, sorted" \
    "$(printf '%s\n' .bench-revision a.txt crates/x/lib.rs deploy/bench/aws/main.tf deploy/bench/aws/scripts/bench-aws.sh)" "$(cat "$work/log.files")"
check "sync never names the untracked secrets, notes or ssh config" 0 "$(grep -c -e envrc -e brief -e tfvars -e ssh_config "$work/log.files")"
check "sync sends from the root of the tree, to the host's ostrel directory, over the ssh config" 1 \
    "$(grep -c "^rsync -az --files-from=.* --from0 -e ssh -F $repo/deploy/bench/aws/ssh_config $repo/ ostrel-bench:ostrel/\$" "$work/log")"
check "sync deletes nothing on the host" 0 "$(grep -c -e --delete "$work/log")"
check "sync leaves no revision file behind" "no" "$([ -e "$repo/.bench-revision" ] && echo yes || echo no)"

run_script FAKE_RSYNC_FAILS=1 -- sync
check "sync exits non-zero when rsync fails" 1 "$([ "$status" -ne 0 ] && echo 1 || echo 0)"
check "sync leaves no revision file behind when rsync fails" "no" "$([ -e "$repo/.bench-revision" ] && echo yes || echo no)"

# --- the revision file is the head and the count of dirty files, as the host will see it.
run_script -- sync
check "the revision file holds the head" "$(git -C "$repo" rev-parse HEAD)" "$(sed -n 1p "$work/log.revision")"
check "the revision file counts the files that are not committed" "dirty files: 6" "$(sed -n 2p "$work/log.revision")"

# --- up applies and moves the nodes; on Postgres the role bootstrap runs on the bench host first, because only the
# host's subnet reaches the database.
bootstrap_line="ssh -F $repo/deploy/bench/aws/ssh_config ostrel-bench cloud-init status --wait > /dev/null && /usr/local/bin/bench-cluster bootstrap"
run_script -- up
check "up on the cache exits 0" 0 "$status"
check "up applies first" 1 "$(grep -c "^tofu -chdir=$repo/deploy/bench/aws apply\$" "$work/log")"
check "up moves the nodes through bench-cluster" 1 "$(grep -c '^bench-cluster up$' "$work/log")"
check "up on the cache opens no ssh" 0 "$(grep -c '^ssh ' "$work/log")"

run_script FAKE_ENV_BACKEND=postgres -- up
check "up on the database exits 0" 0 "$status"
check "up on the database bootstraps on the bench host once cloud-init is done" 1 "$(grep -cxF "$bootstrap_line" "$work/log")"
check "up on the database moves the nodes after the bootstrap" "bench-cluster up" "$(tail -1 "$work/log")"

rm -f "$repo/deploy/bench/aws/ssh_config"
run_script FAKE_ENV_BACKEND=postgres -- up
check "up on the database writes the ssh config it needs when there is none" 1 "$(grep -c "IdentityFile $work/home/.ssh/key\$" "$repo/deploy/bench/aws/ssh_config")"
check "up on the database still bootstraps over the config it wrote" 1 "$(grep -cxF "$bootstrap_line" "$work/log")"

run_script FAKE_ENV_BACKEND=postgres FAKE_SSH_FAILS=1 -- up
check "up fails when the bootstrap on the host, or the cloud-init before it, fails" 1 "$([ "$status" -ne 0 ] && echo 1 || echo 0)"
check "up does not move the nodes when the bootstrap failed" 0 "$(grep -c '^bench-cluster up$' "$work/log")"
check "up says to run the whole of itself again, since migrate and start must follow the bootstrap" 1 "$(grep -c 'once the cause is fixed, run just bench-aws-up again' "$work/out")"

# --- a config whose HostName is not the instance of the state is stale: the host was replaced, and up regenerates it.
cat > "$repo/deploy/bench/aws/ssh_config" << EOF
Host ostrel-bench
    HostName i-stale
    IdentityFile $work/home/.ssh/key
EOF
run_script FAKE_ENV_BACKEND=postgres -- up
check "up on the database regenerates a config whose HostName is not the applied instance" 1 "$(grep -c '^    HostName i-0123$' "$repo/deploy/bench/aws/ssh_config")"
check "up leaves nothing of the stale config behind" 0 "$(grep -c 'i-stale' "$repo/deploy/bench/aws/ssh_config")"
check "up bootstraps over the regenerated config" 1 "$(grep -cxF "$bootstrap_line" "$work/log")"

printf '# kept-by-the-operator\n' >> "$repo/deploy/bench/aws/ssh_config"
run_script FAKE_ENV_BACKEND=postgres -- up
check "up keeps a config whose HostName is the applied instance" 1 "$(grep -c '^# kept-by-the-operator$' "$repo/deploy/bench/aws/ssh_config")"

# --- down removes the config, whose instance dies with the environment; a failed destroy keeps it.
run_script -- down
check "down exits 0" 0 "$status"
check "down destroys through tofu" 1 "$(grep -c "^tofu -chdir=$repo/deploy/bench/aws destroy\$" "$work/log")"
check "down removes the ssh config" "no" "$([ -e "$repo/deploy/bench/aws/ssh_config" ] && echo yes || echo no)"

echo "Host ostrel-bench" > "$repo/deploy/bench/aws/ssh_config"
run_script FAKE_TOFU_FAILS=destroy -- down
check "down fails when the destroy fails" 1 "$([ "$status" -ne 0 ] && echo 1 || echo 0)"
check "down keeps the ssh config when the destroy failed: the host may still be up" "yes" "$([ -e "$repo/deploy/bench/aws/ssh_config" ] && echo yes || echo no)"

# --- ssh: an existing key the script did not make is refused, and its own is replaced.
run_script -- ssh
check "ssh exits 0 where there is no key" 0 "$status"
check "ssh makes a key and a config that names it" 1 "$(grep -c "IdentityFile $work/home/.ssh/key\$" "$repo/deploy/bench/aws/ssh_config")"
first=$(cat "$work/home/.ssh/key.pub")
run_script -- ssh
check "ssh replaces the key it made earlier" 0 "$status"
check "ssh's new key differs from the earlier one" "yes" "$([ "$(cat "$work/home/.ssh/key.pub")" != "$first" ] && echo yes || echo no)"

echo "an operator's own key" > "$work/home/.ssh/key"
echo "ssh-ed25519 AAAA someone@host" > "$work/home/.ssh/key.pub"
run_script -- ssh
check "ssh refuses a key it did not make" 1 "$status"
check "ssh names the key it refused" 1 "$(grep -c "^bench-aws: .*$work/home/.ssh/key" "$work/out")"
check "ssh leaves that key as it was" "an operator's own key" "$(cat "$work/home/.ssh/key")"
check "ssh leaves that public key as it was" "ssh-ed25519 AAAA someone@host" "$(cat "$work/home/.ssh/key.pub")"

rm -f "$work/home/.ssh/key.pub"
run_script -- ssh
check "ssh refuses a private key that has no public key of its own making" 1 "$status"
check "ssh leaves that private key as it was" "an operator's own key" "$(cat "$work/home/.ssh/key")"

if [ "$failures" -ne 0 ]; then
    printf '%s of %s checks failed\n' "$failures" "$cases"
    exit 1
fi
printf 'bench-aws_test: %s checks passed\n' "$cases"
