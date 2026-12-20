#!/bin/sh
# Mutations of the window stage, scored.
#
# Rules this harness follows, which the stage-1 harness did not:
#   - the whole output is captured raw to one file and read afterwards; nothing is filtered at capture time;
#   - a run that times out or is killed is INDETERMINATE, never a kill: nothing observed the mutant. Exit 124
#     (timeout), 137 (SIGKILL) and 143 (SIGTERM) are that set, and 137/143 are also what the build slot's own
#     timeout looks like, which is exactly the unrelated cause that must not be scored as a catch;
#   - a mutation is CAUGHT only where a named test is reported FAILED, not merely where the exit code is not
#     zero; the names are listed with the outcome;
#   - a file is restored by writing its content back and touching it, and the test binaries are hashed before
#     and after, so a run that reused a stale artefact is seen (the trap stage 1 fell into);
#   - two canaries: one says which tree ran, the other that the selection can fail at all.
set -u
cd /work
out=.brief/mutation-stage2-v2.txt
: > "$out"
export CARGO_TERM_COLOR=never

indeterminate=0
survivors=0
canaries_failed=0
controls_failed=0
run_number=0

say() { printf '\n=== %s\n' "$1" >> "$out"; }

# A bound on every run is what makes a hang visible as a hang; without it the harness cannot tell one apart
# from a run that is merely slow, so the harness refuses to run at all.
if ! command -v timeout > /dev/null 2>&1; then
    printf 'PREFLIGHT FAILED: this image has no `timeout`, so a hang could not be scored as one\n' >> "$out"
    exit 1
fi

# runs <selection-kind> <nextest arguments...>: runs one selection, bounded, and prints a fenced block whose
# marker carries the exit code, so that the outcome can be re-derived from this log alone.
run_selection() {
    run_number=$((run_number + 1))
    printf '\n--- run %s begins: %s\n' "$run_number" "$*" >> "$out"
    timeout --signal=TERM --kill-after=60 900 "$@" >> "$out" 2>&1
    code=$?
    printf -- '--- run %s ends exit=%s\n' "$run_number" "$code" >> "$out"
    return $code
}

# score <what> <exit code>: CAUGHT where a named test failed, SURVIVED where everything passed, and
# INDETERMINATE where the run was stopped, could not be built, or matched nothing.
score() {
    what=$1
    code=$2
    failed=$(sed -n "/--- run $run_number begins/,/--- run $run_number ends/p" "$out" \
        | sed -n -e 's/^ *test \([A-Za-z0-9_:]*\) \.\.\. FAILED$/\1/p' \
                 -e 's/^ *FAIL \[.*\] .* \([A-Za-z0-9_:]*\)$/\1/p' \
        | sort -u | tr '\n' ' ')
    ran=$(sed -n "/--- run $run_number begins/,/--- run $run_number ends/p" "$out" \
        | sed -n 's/.*Summary.*\] *\([0-9]*\) tests* run.*/\1/p' | tail -1)
    case "$code" in
        124 | 137 | 143)
            verdict=INDETERMINATE
            why="the run was stopped before anything observed the mutant"
            ;;
        0)
            verdict=SURVIVED
            why="every test of the selection passed with the mutation in place"
            ;;
        100)
            if [ -n "$failed" ]; then
                verdict=CAUGHT
                why="failed: $failed"
            else
                verdict=INDETERMINATE
                why="the run failed with no test reported FAILED"
            fi
            ;;
        *)
            verdict=INDETERMINATE
            why="the run neither passed nor reported a failing test (a build or a selection that matched nothing)"
            ;;
    esac
    printf 'OUTCOME %s: %s (exit=%s, tests run=%s) %s\n' "$verdict" "$what" "$code" "${ran:-unknown}" "$why" >> "$out"
    case "$verdict" in
        INDETERMINATE) indeterminate=$((indeterminate + 1)) ;;
        SURVIVED) survivors=$((survivors + 1)) ;;
        *) ;;
    esac
}

# score_control <what> <exit code>: a control runs the same selection with the mutation taken out, so passing
# is the right outcome and a failure means the harness, not the code, is what changed. Scoring it with `score`
# would call a correct control a survivor, which is why it has a scorer of its own.
score_control() {
    what=$1
    code=$2
    ran=$(sed -n "/--- run $run_number begins/,/--- run $run_number ends/p" "$out" \
        | sed -n 's/.*Summary.*\] *\([0-9]*\) tests* run.*/\1/p' | tail -1)
    case "$code" in
        124 | 137 | 143)
            verdict="INDETERMINATE"
            why="the control was stopped, so the mutation it answers for is unproven"
            indeterminate=$((indeterminate + 1))
            ;;
        0)
            verdict="CONTROL PASSED"
            why="the selection passes with the mutation taken out"
            ;;
        *)
            verdict="CONTROL FAILED"
            why="the selection does not pass without the mutation: the evidence of this mutation is void"
            controls_failed=$((controls_failed + 1))
            ;;
    esac
    printf 'OUTCOME %s: %s (exit=%s, tests run=%s) %s\n' "$verdict" "$what" "$code" "${ran:-unknown}" "$why" >> "$out"
}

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
binaries() { printf '%s+%s' "$(hash_of "$(unit_binary)")" "$(hash_of "$(e2e_binary)")"; }

keep() { cp "$1" "$1.before-mutation"; }
source_hash() { sha256sum "$1" | cut -d" " -f1; }
restore() { cp "$1.before-mutation" "$1"; touch "$1"; rm -f "$1.before-mutation"; }
mutate() { python3 -I "$1" && touch "$2"; }

# The first canary: that the runs on either side of a restore compiled different trees, and that the source
# the restore left behind is the one the mutation started from. The binaries say the first: a mutation that
# was not compiled in leaves them equal, which is the trap of the stage-1 harness. They cannot say the second,
# because a debug build of this workspace is not byte-for-byte reproducible across relinks — the source hash
# says that instead. Neither says anything about whether an assertion can fail: that is the second canary.
tree_canary() {
    printf 'CANARY tree: binaries mutated=%s restored=%s; source before=%s after=%s\n' "$1" "$2" "$3" "$4" >> "$out"
    held=yes
    if [ "$1" = "$2" ]; then
        printf 'CANARY tree FAILED: the mutated and the restored runs used the same binaries\n' >> "$out"
        held=no
    fi
    if [ "$3" != "$4" ]; then
        printf 'CANARY tree FAILED: the restored source is not the source the mutation started from\n' >> "$out"
        held=no
    fi
    if [ "$held" = yes ]; then
        printf 'CANARY tree held: the mutation was compiled in, and the source is back\n' >> "$out"
    else
        canaries_failed=$((canaries_failed + 1))
    fi
}

window=crates/ostrel-e2e/src/polyglot/window.rs
refusal=crates/ostrel-e2e/src/polyglot/refusal.rs

####################################################################################################
# The second canary: a break that a named test must report, run through the selection the mutations of the
# window use. It says the selection reaches tests that can fail; it says nothing about what is untested.
####################################################################################################
say "canary: a case whose verdict is wrong must be reported by a named test"
keep $window
cat > /tmp/canary-support.py <<'MUT'
path = 'crates/ostrel-e2e/src/polyglot/window.rs'
source = open(path).read()
assert '            Self::Inside => SdkSupport::Supported,' in source
open(path, 'w').write(
    source.replace('            Self::Inside => SdkSupport::Supported,',
                   '            Self::Inside => SdkSupport::Deprecated,')
)
MUT
mutate /tmp/canary-support.py $window
run_selection cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
    -E 'test(/polyglot::window::/)'
code=$?
score "canary: the window selection can fail" "$code"
if sed -n "/--- run $run_number begins/,/--- run $run_number ends/p" "$out" \
    | grep -qE '^ *(FAIL \[.*|test )[^ ]*every_case_is_a_release_the_window_treats_as_the_case_says( \.\.\. FAILED)?$'; then
    printf 'CANARY behaviour held: every_case_is_a_release_the_window_treats_as_the_case_says reported the break\n' >> "$out"
else
    printf 'CANARY behaviour FAILED: no named test of the selection reported the break\n' >> "$out"
    canaries_failed=$((canaries_failed + 1))
fi
restore $window

####################################################################################################
# 1. A case whose release the window does not treat as the case says.
####################################################################################################
file=$window
keep $window
source_before=$(source_hash $file)
cat > /tmp/mutate-release.py <<'MUT'
path = 'crates/ostrel-e2e/src/polyglot/window.rs'
source = open(path).read()
assert '            Self::Deprecated => minors_past(supported_minors()),' in source
open(path, 'w').write(
    source.replace('            Self::Deprecated => minors_past(supported_minors()),',
                   '            Self::Deprecated => stamped,')
)
MUT
mutate /tmp/mutate-release.py $window
mutated=$(binaries)
say "1. a deprecated case whose release in fact supports the stamp"
run_selection cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
    -E 'test(/polyglot::window::/)'
score "1a. the derivation of the releases" $?
run_selection env OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
    -E 'test(/^polyglot_window::a_session_below_the_window_of_a_release_is_welcomed_as_deprecated$/)'
score "1b. the welcome read at the wire" $?
restore $window
restored=$(binaries)
tree_canary "$mutated" "$restored" "$source_before" "$(source_hash $file)"
say "1. control: the same selections with the release put back"
run_selection cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
    -E 'test(/polyglot::window::/)'
score_control "1a. control" $?
run_selection env OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
    -E 'test(/^polyglot_window::a_session_below_the_window_of_a_release_is_welcomed_as_deprecated$/)'
score_control "1b. control" $?

####################################################################################################
# 2. A release below the window that in fact serves the stamp.
####################################################################################################
file=$window
keep $window
source_before=$(source_hash $file)
cat > /tmp/mutate-below.py <<'MUT'
path = 'crates/ostrel-e2e/src/polyglot/window.rs'
source = open(path).read()
assert '            Self::BelowTheWindow => minors_past(supported_minors() + DEPRECATED_BAND),' in source
open(path, 'w').write(
    source.replace('            Self::BelowTheWindow => minors_past(supported_minors() + DEPRECATED_BAND),',
                   '            Self::BelowTheWindow => stamped,')
)
MUT
mutate /tmp/mutate-below.py $window
mutated=$(binaries)
say "2. a release below the window that in fact serves the stamp"
run_selection env OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
    -E 'test(/^polyglot_window::(rust_below_the_window|a_session_below_what_a_release_serves_is_refused)$/)'
score "2. the refused cell and the refused session" $?
restore $window
restored=$(binaries)
tree_canary "$mutated" "$restored" "$source_before" "$(source_hash $file)"
say "2. control: the same cells with the release put back"
run_selection env OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
    -E 'test(/^polyglot_window::(rust_below_the_window|a_session_below_what_a_release_serves_is_refused)$/)'
score_control "2. control" $?

####################################################################################################
# 3. A responder that says what its own sdk wrapped the refusal in.
####################################################################################################
file=$refusal
keep $refusal
source_before=$(source_hash $file)
cat > /tmp/mutate-refusal.py <<'MUT'
path = 'crates/ostrel-e2e/src/polyglot/refusal.rs'
source = open(path).read()
assert 'node_refusal(failure).unwrap_or_else(|| chain_of(failure))' in source
open(path, 'w').write(
    source.replace('node_refusal(failure).unwrap_or_else(|| chain_of(failure))',
                   'chain_of(failure)')
)
MUT
mutate /tmp/mutate-refusal.py $refusal
mutated=$(binaries)
say "3. a responder that says its own words instead of the message of the node"
run_selection cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
    -E 'test(/polyglot::refusal::/)'
score "3a. what a fixture says of a refusal" $?
run_selection env OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
    -E 'test(/^polyglot_window::rust_of_an_earlier_line$/)'
score "3b. the refused responder of a cell" $?
restore $refusal
restored=$(binaries)
tree_canary "$mutated" "$restored" "$source_before" "$(source_hash $file)"
say "3. control: the same with the message of the node put back"
run_selection env OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
    -E 'test(/^polyglot_window::rust_of_an_earlier_line$/)'
score_control "3b. control" $?

####################################################################################################
# 4. A caller that prints its own words instead of the detail the refused outcome carried.
####################################################################################################
file=$refusal
keep $refusal
source_before=$(source_hash $file)
cat > /tmp/mutate-detail.py <<'MUT'
path = 'crates/ostrel-e2e/src/polyglot/refusal.rs'
source = open(path).read()
assert '    if detail.is_empty() {' in source
open(path, 'w').write(source.replace('    if detail.is_empty() {', '    if true {'))
MUT
mutate /tmp/mutate-detail.py $refusal
mutated=$(binaries)
say "4. a caller that says what its own sdk made of the refused outcome"
run_selection cargo nextest run -p ostrel-e2e --lib --all-features --locked --no-fail-fast \
    -E 'test(/polyglot::refusal::/)'
score "4a. the rule the message of a refused call follows" $?
run_selection env OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
    -E 'test(/^polyglot_window::rust_below_the_window$/)'
score "4b. the refused caller of a cell" $?
restore $refusal
restored=$(binaries)
tree_canary "$mutated" "$restored" "$source_before" "$(source_hash $file)"
say "4. control: the same with the detail of the outcome put back"
run_selection env OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked --no-fail-fast \
    -E 'test(/^polyglot_window::rust_below_the_window$/)'
score_control "4b. control" $?

say "the tree after the mutations"
git status --short >> "$out" 2>&1

printf '\nTOTALS indeterminate=%s survivors=%s controls_failed=%s canaries_failed=%s\n' \
    "$indeterminate" "$survivors" "$controls_failed" "$canaries_failed" >> "$out"
if [ "$indeterminate" -ne 0 ] || [ "$survivors" -ne 0 ] || [ "$controls_failed" -ne 0 ] \
    || [ "$canaries_failed" -ne 0 ]; then
    printf 'THE RUN IS NOT CLEAN\n' >> "$out"
    exit 1
fi
printf 'every mutation was caught by a named test, every control passed, both canaries held\n' >> "$out"
