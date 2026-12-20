set -u
cd /work/sdks/ts
S=packages/sdk/src
T=$S/propagation.test.ts
run() { npx vitest run $T 2>&1 | sed 's/\x1b\[[0-9;]*m//g'; }
echo WIRING-START
cd /work/sdks/ts && npx prettier --write packages/sdk/src/propagation.ts packages/sdk/src/propagation.test.ts packages/sdk/src/responder >/dev/null 2>&1; echo PRETTIER-WRITTEN
echo FULL-START; npx vitest run packages/sdk 2>&1 | sed 's/\x1b\[[0-9;]*m//g'; echo FULL-END
echo PRETTIER-START; npx prettier --check packages/sdk/src/propagation.ts packages/sdk/src/propagation.test.ts packages/sdk/src/responder 2>&1 | grep -v notice; echo PRETTIER-DONE
echo BASE-START; run; echo BASE-END
echo TSC-START; npx tsc -p packages/sdk 2>&1; echo "TSC-EXIT $?"; echo ESLINT-START; npx eslint --max-warnings 0 $S/propagation.ts $S/propagation.test.ts $S/responder 2>&1 | grep -v notice; echo "ESLINT-DONE"
mutate() { # name file python-old python-new
  name=$1; f=$2; old=$3; new=$4
  orig=$(mktemp); cp $f $orig
  OLD="$old" NEW="$new" F="$f" python3 - <<'PY'
import os
f=os.environ['F']; s=open(f).read(); o=os.environ['OLD']; n=os.environ['NEW']
assert s.count(o)==1, 'pattern count %d'%s.count(o)
open(f,'w').write(s.replace(o,n))
PY
  rc=$?
  if [ $rc -ne 0 ]; then echo "MUTATION-NOT-APPLIED $name"; else
    cmp -s $orig $f && echo "MUTATION-NOT-APPLIED $name (identical)" || echo "MUTATION-APPLIED $name"
    echo "$name-START"; run; echo "$name-END"
  fi
  cp $orig $f; cmp $orig $f && echo "CMP-IDENTICAL $name"; rm -f $orig
}
mutate M1 $S/propagation.ts "  if (received !== undefined) {
    return received;
  }" "  if (received === 'never') {
    return received;
  }"
mutate M2 $S/propagation.ts ".filter(([key]) => isBaggageKey(key))" ".filter(() => true)"
mutate M3 $S/propagation.ts ".filter(([key]) => isBaggageKey(key))" ".filter(([key]) => /^[a-z0-9]+\$/.test(key))"
mutate M4 $S/propagation.ts "entry.metadata?.toString() ?? '']" "'']"
mutate M5 $S/responder/trace.ts "received.matches(membersOf(active))" "true"
echo END
