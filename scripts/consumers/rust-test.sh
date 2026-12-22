#!/usr/bin/env sh
# Tests that consume-rust.sh cannot pass on code the repository built, and cannot pass without a call. Each case
# is a consumer that looks like the real one and is wrong in one way; each must fail, naming that way. The
# consumer that is not wrong is `just consume-rust`, which runs the same script without a mutation.
# Needs the packed crates, a node (OSTREL_BIN or OSTREL_IMAGE) and Docker, as consume-rust.sh does.
# Usage: scripts/consumers/rust-test.sh <directory of the .crate files>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
case ${1:-} in
    "") echo "usage: rust-test.sh <directory of the .crate files>" >&2; exit 2 ;;
    /*) crates=$1 ;;
    *) crates=$PWD/$1 ;;
esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM
failures=0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

# The consumer as the release holds it, built once, so that the cases that need a stub the build wrote have one.
OSTREL_CONSUMER_WORK=$work/clean sh "$here/consume-rust.sh" "$crates" > "$work/clean.log" 2>&1 || {
    cat "$work/clean.log" >&2
    fail "the consumer as the release holds it does not pass"
}

# The consumer made of the template with one mutation, run against the crates: it must fail with $2 in what it said.
refuses() {
    name=$1
    expected=$2
    consumer=$work/$name
    cp -R "$here/rust" "$consumer"
    mutate "$consumer"
    if sh "$here/consume-rust.sh" "$crates" "$consumer" > "$work/$name.log" 2>&1; then
        fail "$name: passed"
    elif ! grep -qF -- "$expected" "$work/$name.log"; then
        fail "$name: failed without saying: $expected"
        sed 's/^/    /' "$work/$name.log" >&2
    else
        echo "ok: $name refused: $expected"
    fi
}

mutate() { sed -i.bak 's|"call" => runtime.block_on(call(flags(arguments)?)),|"call" => Ok(()),|' "$1/main.rs"; rm "$1/main.rs.bak"; }
refuses silent-consumer "the consumer made no call: its caller printed no \`reply\` line"

mutate() {
    stub=$(cat "$work/clean/out-dir")/consumer.words.v1.rs
    cp "$stub" "$1/words.rs"
    sed -i.bak 's|include!(concat!(env!("OUT_DIR"), "/consumer.words.v1.rs"));|include!("words.rs");|' "$1/main.rs"
    rm "$1/main.rs.bak"
}
refuses stubs-from-the-repository "words.rs: a generated stub lies in the consumer's own tree"

# The second execution of the operation is the one that surfaces only once the responder is asked to end, after the
# caller has its reply: a harness that reads the responder before ending it never sees it.
mutate() { sed -i.bak 's|terminated.recv().await;|terminated.recv().await; println!("handled Grüße ✓ 你好");|' "$1/main.rs"; rm "$1/main.rs.bak"; }
refuses a-responder-that-handles-twice "the responder handled 2 calls, not exactly one"

# The three ways a stub that is not the one the build wrote can reach the compile. The stub the clean run wrote stands
# for one the repository generated: it was written for another run, so it names another one.
clean_stub() { printf '%s/consumer.words.v1.rs' "$(cat "$work/clean/out-dir")"; }
include_line='include!(concat!(env!("OUT_DIR"), "/consumer.words.v1.rs"));'

mutate() {
    stub=$(clean_stub)
    sed -i.bak "s|$include_line|include!(\"$stub\");|" "$1/main.rs"
    rm "$1/main.rs.bak"
}
refuses an-included-stub-of-another-build "the consumer compiled a file that is neither its own source nor written by its build"

mutate() {
    grep -vF 'ostrel_sdk::require_runtime' "$(clean_stub)" > "$1/words.rs"
    sed -i.bak "s|$include_line|include!(\"words.rs\");|" "$1/main.rs"
    rm "$1/main.rs.bak"
}
refuses a-stub-without-the-runtime-check "the consumer did not compile the stub its build wrote"

mutate() {
    printf 'fn main() { std::fs::copy("%s", format!("{}/consumer.words.v1.rs", std::env::var("OUT_DIR").unwrap())).unwrap(); }\n' "$(clean_stub)" > "$1/build.rs"
}
refuses a-build-script-of-the-template "the template carries a build script"

# A caller whose stub was generated for another run names that run, whatever its text says.
mutate() { sed -i.bak 's|words::Run::default().as_str_name()|"RUN_UNSET"|' "$1/main.rs"; rm "$1/main.rs.bak"; }
refuses a-stub-of-another-run "run=RUN_UNSET"

# A consumer whose two sides print what the harness waits for and never reach a node: the reply and the one `handled`
# line are right, so only the record of the call in Redis shows that it did not go through the Backend.
mutate() {
    sed -i.bak 's|"respond" => runtime.block_on(respond(flags(arguments)?)),|"respond" => runtime.block_on(pretend_to_respond()),|; s|"call" => runtime.block_on(call(flags(arguments)?)),|"call" => runtime.block_on(pretend_to_call()),|' "$1/main.rs"
    rm "$1/main.rs.bak"
    cat >> "$1/main.rs" <<'PRETENCE'

async fn pretend_to_respond() -> Result<(), Box<dyn Error>> {
    println!("ready");
    println!("handled Grüße ✓ 你好");
    signal(SignalKind::terminate())?.recv().await;
    Ok(())
}

async fn pretend_to_call() -> Result<(), Box<dyn Error>> {
    println!(
        "reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-rust run={}",
        words::Run::default().as_str_name()
    );
    Ok(())
}
PRETENCE
}
refuses a-consumer-that-never-reaches-a-node "Redis holds no record of the call"

mutate() { printf '\n[patch.crates-io]\n' >> "$1/Cargo.toml.in"; }
refuses a-patch-section "the manifest has a [patch] section"

mutate() { sed -i.bak 's|^@DEPENDENCIES@|ostrel-sdk = { path = "/work/crates/ostrel-sdk" }|' "$1/Cargo.toml.in"; rm "$1/Cargo.toml.in.bak"; }
refuses a-path-dependency "ostrel-sdk: the manifest takes it from a path"

mutate() { printf '\n[replace]\n' >> "$1/Cargo.toml.in"; }
refuses a-replace-section "the manifest has a [replace] section"

mutate() { sed -i.bak 's|^\[workspace\]|[workspace]\nmembers = ["."]|' "$1/Cargo.toml.in"; rm "$1/Cargo.toml.in.bak"; }
refuses a-workspace-of-members "the manifest is a workspace of members: ."

mutate() { sed -i.bak 's|^@DEPENDENCIES@|ostrel-sdk = { git = "https://example.invalid/ostrel" }|' "$1/Cargo.toml.in"; rm "$1/Cargo.toml.in.bak"; }
refuses a-git-dependency "ostrel-sdk: the manifest takes it from a git repository"

mutate() { sed -i.bak 's|^edition = "2021"|edition = "2021"\nbuild = "mine.rs"|' "$1/Cargo.toml.in"; rm "$1/Cargo.toml.in.bak"; }
refuses a-named-build-script "the manifest names a build script of its own"

# The settings of the machine are not the consumer's: a compiler flag that cannot work, in the environment, must not
# reach the build, and cargo settings above the directory it is built in refuse the build.
exchange=$(cd "$here/../.." && cargo metadata --format-version 1 --no-deps | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/debug/ostrel-e2e-consumer-exchange
if OSTREL_CONSUMER_EXCHANGE=$exchange RUSTFLAGS=--no-such-flag CARGO_BUILD_RUSTFLAGS=--no-such-flag RUSTC_WRAPPER=/nonexistent/wrapper \
    sh "$here/consume-rust.sh" "$crates" > "$work/environment.log" 2>&1; then
    echo "ok: a-machine-whose-environment-sets-compiler-flags built the consumer without reading them"
else
    cat "$work/environment.log" >&2
    fail "a-machine-whose-environment-sets-compiler-flags: its flags reached the build"
fi

mkdir -p "$work/above/.cargo" "$work/above/under"
printf '[build]\nrustflags = ["--no-such-flag"]\n' > "$work/above/.cargo/config.toml"
if OSTREL_CONSUMER_WORK=$work/above/under sh "$here/consume-rust.sh" "$crates" > "$work/above.log" 2>&1; then
    fail "a-directory-with-cargo-settings-above-it: passed"
elif grep -qF -- "would be read by the build of the consumer" "$work/above.log"; then
    echo "ok: a-directory-with-cargo-settings-above-it refused"
else
    fail "a-directory-with-cargo-settings-above-it: failed without saying so"
    sed 's/^/    /' "$work/above.log" >&2
fi

[ "$failures" -eq 0 ] || exit 1
echo "rust-test: every case of a consumer that cannot count was refused"
