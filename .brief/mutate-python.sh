#!/usr/bin/env sh
# Proves the Python cells of the matrix and the window can fail: each mutation is scored by the *named* tests
# that fail, each is answered by a control run of the same selection with the mutation taken out, and the
# sources of the fixtures are hashed before and after so a run on a stale tree is seen.
# A run stopped by a timeout (124, 137, 143) is INDETERMINATE and never a kill.
set -u
cd /work
export OSTREL_E2E_POLYGLOT=1
out=/work/.brief/mutation-python.txt
: > "$out"

selection='test(/^polyglot::(python|rust)_calls_(python|rust)$/) + test(/^polyglot_window::python_/)'
fixtures=/work/sdks/python/fixtures/matrix
run_number=0
indeterminate=0
survivors=0
controls_failed=0

sources() {
    find "$fixtures" -name '*.py' -print0 | sort -z | xargs -0 cat | sha256sum | cut -d' ' -f1
}

play() {
    run_number=$((run_number + 1))
    printf -- '--- run %s begins: %s\n' "$run_number" "$1" >> "$out"
    cargo nextest run -p ostrel-e2e --all-features --locked -E "$selection" >> "$out" 2>&1
    code=$?
    printf -- '--- run %s ends exit=%s\n' "$run_number" "$code" >> "$out"
    return $code
}

failed_tests() {
    sed -n "/--- run $run_number begins/,/--- run $run_number ends/p" "$out" \
        | sed -n 's/^ *FAIL .* \([^ ]*\)$/\1/p' | sort -u | tr '\n' ' '
}

ran_tests() {
    sed -n "/--- run $run_number begins/,/--- run $run_number ends/p" "$out" \
        | sed -n 's/.*Summary.*\] *\([0-9]*\) tests* run.*/\1/p' | tail -1
}

score() {
    what=$1
    code=$2
    ran=$(ran_tests)
    case "$code" in
        124 | 137 | 143)
            verdict="INDETERMINATE"; why="the run was stopped, so this mutation is unproven"
            indeterminate=$((indeterminate + 1)) ;;
        0)
            verdict="SURVIVED"; why="every test of the selection passed with the mutation in place"
            survivors=$((survivors + 1)) ;;
        *)
            verdict="CAUGHT"; why="failed: $(failed_tests)" ;;
    esac
    printf 'OUTCOME %s: %s (exit=%s, tests run=%s) %s\n' \
        "$verdict" "$what" "$code" "${ran:-unknown}" "$why" >> "$out"
}

score_control() {
    what=$1
    code=$2
    ran=$(ran_tests)
    case "$code" in
        124 | 137 | 143)
            verdict="INDETERMINATE"; why="the control was stopped: the mutation it answers for is unproven"
            indeterminate=$((indeterminate + 1)) ;;
        0)
            verdict="CONTROL PASSED"; why="the selection passes with the mutation taken out" ;;
        *)
            verdict="CONTROL FAILED"
            why="the selection does not pass without the mutation; its evidence is void: $(failed_tests)"
            controls_failed=$((controls_failed + 1)) ;;
    esac
    printf 'OUTCOME %s: %s (exit=%s, tests run=%s) %s\n' \
        "$verdict" "$what" "$code" "${ran:-unknown}" "$why" >> "$out"
}

before=$(sources)
printf 'PREFLIGHT sources=%s\n' "$before" >> "$out"
play "preflight: the selection passes untouched" ; preflight=$?
score_control "0. preflight, nothing mutated" $preflight

# 1. The answer of the Python responder stops carrying the name of the SDK that wrote it, which is the only
#    thing that tells a cell which runtime served it.
cp "$fixtures/responder.py" /tmp/responder.py.keep
sed -i 's|order_id=f"{request.order_id}@{ostrel.SDK_NAME}"|order_id=request.order_id|' "$fixtures/responder.py"
grep -q 'order_id=request.order_id' "$fixtures/responder.py" || printf 'MUTATION 1 WAS NOT APPLIED\n' >> "$out"
play "1. the answer of the Python responder carries no sdk name" ; score "1. the answer of the Python responder carries no sdk name" $?
cp /tmp/responder.py.keep "$fixtures/responder.py"
play "1. control" ; score_control "1. control" $?

# 2. A refused Python responder prints what its own SDK wrapped the refusal in instead of the node's message.
cp "$fixtures/refusal.py" /tmp/refusal.py.keep
sed -i 's|    if isinstance(failed, ServeError) and failed.message:|    if False:|' "$fixtures/refusal.py"
grep -q 'if False:' "$fixtures/refusal.py" || printf 'MUTATION 2 WAS NOT APPLIED\n' >> "$out"
play "2. a refused Python responder prints its SDK's prose" ; score "2. a refused Python responder prints its SDK's prose" $?
cp /tmp/refusal.py.keep "$fixtures/refusal.py"
play "2. control" ; score_control "2. control" $?

# 4. The transcript of the Python caller gains a character, which only a cell that reads what the caller
#    printed can see.
cp "$fixtures/caller.py" /tmp/caller.py.keep
sed -i 's|_say(f"response {answered.order_id}")|_say(f"response {answered.order_id}!")|' "$fixtures/caller.py"
grep -q 'order_id}!' "$fixtures/caller.py" || printf 'MUTATION 4 WAS NOT APPLIED\n' >> "$out"
play "4. the Python caller prints a transcript of its own" ; score "4. the Python caller prints a transcript of its own" $?
cp /tmp/caller.py.keep "$fixtures/caller.py"
play "4. control" ; score_control "4. control" $?

# 3. The fixture the matrix starts is not there at all: the cells must fail by naming it, not pass by
#    reporting a gap the register no longer records.
mv /work/sdks/python/fixtures/responder /tmp/responder.wrapper.keep
play "3. the Python responder fixture is not built" ; score "3. the Python responder fixture is not built" $?
mv /tmp/responder.wrapper.keep /work/sdks/python/fixtures/responder
play "3. control" ; score_control "3. control" $?

after=$(sources)
printf 'CANARY tree: sources before=%s after=%s\n' "$before" "$after" >> "$out"
if [ "$before" = "$after" ]; then
    printf 'CANARY tree held: the fixtures are back as they were\n' >> "$out"
else
    printf 'CANARY tree FAILED: the fixtures are not what the run started from\n' >> "$out"
    controls_failed=$((controls_failed + 1))
fi

printf '\nTOTALS indeterminate=%s survivors=%s controls_failed=%s\n' \
    "$indeterminate" "$survivors" "$controls_failed" >> "$out"
if [ "$indeterminate" -ne 0 ] || [ "$survivors" -ne 0 ] || [ "$controls_failed" -ne 0 ]; then
    printf 'THE RUN IS NOT CLEAN\n' >> "$out"
    exit 1
fi
printf 'every mutation was caught by a named test, every control passed, the tree is back\n' >> "$out"
