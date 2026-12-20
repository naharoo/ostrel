#!/bin/sh
# Shows that the window cells fail where the release, the stamp's verdict or a fixture's refusal is wrong, and
# that they pass again once it is put back. Immune to the trap of the stage-1 harness: a file is restored by
# writing its content and touching it, and the test binary the run used is hashed before and after, so a run
# that reused a stale artefact is seen instead of being believed.
set -u
cd /work
out=.brief/mutation-stage2.txt
: > $out
export CARGO_TERM_COLOR=never

say() { printf '\n=== %s\n' "$1" >> $out; }

# The executable of the lib tests of ostrel-e2e, whose hash says whether a change was compiled in.
unit_binary() {
  cargo test -p ostrel-e2e --lib --no-run --all-features --locked --message-format=json 2>/dev/null \
    | python3 -I -c '
import sys, json
for line in sys.stdin:
    try:
        message = json.loads(line)
    except ValueError:
        continue
    if message.get("profile", {}).get("test") and message.get("executable"):
        print(message["executable"])
' | tail -1
}

e2e_binary() {
  cargo test -p ostrel-e2e --test e2e --no-run --all-features --locked --message-format=json 2>/dev/null \
    | python3 -I -c '
import sys, json
for line in sys.stdin:
    try:
        message = json.loads(line)
    except ValueError:
        continue
    if message.get("profile", {}).get("test") and message.get("executable"):
        print(message["executable"])
' | tail -1
}

hash_of() { sha256sum "$1" 2>/dev/null | cut -d" " -f1; }

# The hashes of both test binaries at once: a mutation of the module changes whichever of them a run uses.
binaries() { printf '%s+%s' "$(hash_of "$(unit_binary)")" "$(hash_of "$(e2e_binary)")"; }

# write_file <path> <marker-file>: restores by content, never by a copy whose age cargo may believe.
restore() {
  cp "$2" "$1"
  touch "$1"
}

mutate() {
  python3 -I "$1"
  touch "$2"
}

keep() { cp "$1" "$1.before-mutation"; }

report_binaries() {
  printf 'the test binaries: mutated=%s restored=%s original=%s\n' "$1" "$2" "$3" >> $out
  if [ "$1" = "$2" ]; then
    printf 'THE HARNESS IS BLIND: the mutated and the restored runs used the same binary\n' >> $out
  fi
  if [ "$2" != "$3" ]; then
    printf 'THE HARNESS IS BLIND: the restored binary is not the one the original source builds\n' >> $out
  fi
}

#### 1. A case whose release the window does not treat as the case says.
window=crates/ostrel-e2e/src/polyglot/window.rs
keep $window
original_unit=$(binaries)
cat > /tmp/mutate-release.py <<'PY'
path = 'crates/ostrel-e2e/src/polyglot/window.rs'
source = open(path).read()
assert 'Self::Deprecated => minors_past(supported_minors()),' in source
open(path, 'w').write(
    source.replace('Self::Deprecated => minors_past(supported_minors()),',
                   'Self::Deprecated => stamped,')
)
PY
mutate /tmp/mutate-release.py $window
mutated_unit=$(binaries)
say "a deprecated case whose release the window calls supported"
cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
  -E 'test(/polyglot::window::/)' >> $out 2>&1
echo "exit=$?" >> $out
cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
  -E 'test(/^polyglot_window::a_session_below_the_window_of_a_release_is_welcomed_as_deprecated$/)' >> $out 2>&1
echo "exit=$?" >> $out
restore $window $window.before-mutation
restored_unit=$(binaries)
report_binaries "$mutated_unit" "$restored_unit" "$original_unit"
say "the same cases with the release put back"
cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
  -E 'test(/polyglot::window::/)' >> $out 2>&1
echo "exit=$?" >> $out
cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
  -E 'test(/^polyglot_window::a_session_below_the_window_of_a_release_is_welcomed_as_deprecated$/)' >> $out 2>&1
echo "exit=$?" >> $out

#### 2. A release that serves what it must refuse.
original_unit=$(binaries)
cat > /tmp/mutate-below.py <<'PY'
path = 'crates/ostrel-e2e/src/polyglot/window.rs'
source = open(path).read()
assert 'Self::BelowTheWindow => minors_past(supported_minors() + DEPRECATED_BAND),' in source
open(path, 'w').write(
    source.replace('Self::BelowTheWindow => minors_past(supported_minors() + DEPRECATED_BAND),',
                   'Self::BelowTheWindow => stamped,')
)
PY
mutate /tmp/mutate-below.py $window
mutated_unit=$(binaries)
say "a release below the window that in fact serves the stamp"
OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
  -E 'test(/^polyglot_window::(rust_below_the_window|a_session_below_what_a_release_serves_is_refused)$/)' >> $out 2>&1
echo "exit=$?" >> $out
restore $window $window.before-mutation
restored_unit=$(binaries)
report_binaries "$mutated_unit" "$restored_unit" "$original_unit"
say "the same cells with the release put back"
OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
  -E 'test(/^polyglot_window::(rust_below_the_window|a_session_below_what_a_release_serves_is_refused)$/)' >> $out 2>&1
echo "exit=$?" >> $out
rm -f $window.before-mutation

#### 3. A fixture that prints its own wrapper instead of the message the node gave.
refusal=crates/ostrel-e2e/src/polyglot/refusal.rs
keep $refusal
original_unit=$(binaries)
cat > /tmp/mutate-refusal.py <<'PY'
path = 'crates/ostrel-e2e/src/polyglot/refusal.rs'
source = open(path).read()
assert 'node_refusal(failure).unwrap_or_else(|| chain_of(failure))' in source
open(path, 'w').write(
    source.replace('node_refusal(failure).unwrap_or_else(|| chain_of(failure))',
                   'chain_of(failure)')
)
PY
mutate /tmp/mutate-refusal.py $refusal
mutated_unit=$(binaries)
say "a fixture that says what its own sdk wrapped the refusal in"
cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
  -E 'test(/polyglot::refusal::/)' >> $out 2>&1
echo "exit=$?" >> $out
OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
  -E 'test(/^polyglot_window::rust_of_an_earlier_line$/)' >> $out 2>&1
echo "exit=$?" >> $out
restore $refusal $refusal.before-mutation
restored_unit=$(binaries)
report_binaries "$mutated_unit" "$restored_unit" "$original_unit"
say "the same cell with the message of the node put back"
cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
  -E 'test(/polyglot::refusal::/)' >> $out 2>&1
echo "exit=$?" >> $out
OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
  -E 'test(/^polyglot_window::rust_of_an_earlier_line$/)' >> $out 2>&1
echo "exit=$?" >> $out
rm -f $refusal.before-mutation

#### 4. A caller that prints its own words instead of the message the outcome of the node carried.
keep $refusal
original_unit=$(binaries)
cat > /tmp/mutate-detail.py <<'MUT'
path = 'crates/ostrel-e2e/src/polyglot/refusal.rs'
source = open(path).read()
assert '    if detail.is_empty() {' in source
open(path, 'w').write(source.replace('    if detail.is_empty() {', '    if true {'))
MUT
mutate /tmp/mutate-detail.py $refusal
mutated_unit=$(binaries)
say "a caller that says what its own sdk made of the refused outcome"
cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
  -E 'test(/polyglot::refusal::/)' >> $out 2>&1
echo "exit=$?" >> $out
OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
  -E 'test(/^polyglot_window::rust_below_the_window$/)' >> $out 2>&1
echo "exit=$?" >> $out
restore $refusal $refusal.before-mutation
restored_unit=$(binaries)
report_binaries "$mutated_unit" "$restored_unit" "$original_unit"
say "the same cell with the message of the outcome put back"
cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
  -E 'test(/polyglot::refusal::/)' >> $out 2>&1
echo "exit=$?" >> $out
OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
  -E 'test(/^polyglot_window::rust_below_the_window$/)' >> $out 2>&1
echo "exit=$?" >> $out
rm -f $refusal.before-mutation

say "the tree after the mutations"
git status --short >> $out 2>&1
