set -u
cd /work/sdks/ts
S=packages/sdk/src
echo SWEEP-START
echo BUILD-START; npm run build 2>&1 | tail -5; echo "BUILD-EXIT $?"; echo BUILD-DONE
echo GOLDEN-START; npm run check:golden 2>&1; echo "GOLDEN-EXIT $?"; echo GOLDEN-DONE
T="$S/outcome.test.ts $S/ostrel.broadcast.test.ts"
run() { npx vitest run $T 2>&1 | sed 's/\x1b\[[0-9;]*m//g'; }
echo BASE-START; run; echo BASE-END
mutate() { name=$1; f=$2; old=$3; new=$4
  orig=$(mktemp); cp $f $orig
  OLD="$old" NEW="$new" F="$f" python3 - <<'PY'
import os
f=os.environ['F']; s=open(f).read(); o=os.environ['OLD']; n=os.environ['NEW']
assert s.count(o)==1, 'count %d'%s.count(o)
open(f,'w').write(s.replace(o,n))
PY
  if [ $? -eq 0 ] && ! cmp -s $orig $f; then echo "MUTATION-APPLIED $name"; echo "$name-START"; run; echo "$name-END"; else echo "MUTATION-NOT-APPLIED $name"; fi
  cp $orig $f; cmp $orig $f && echo "CMP-IDENTICAL $name"; rm -f $orig; }
mutate I1 $S/outcome.ts "interruption: interruptionInfo(failure.interruption)," "interruption: undefined,"
mutate I2 $S/outcome.ts "? { kind: cause.kind, code: cause.code }" "? { kind: cause.kind, code: undefined }"
mutate I3 $S/outcome.ts "? { kind: cause.kind, code: undefined }
          : undefined," "? undefined
          : undefined,"
mutate I4 $S/outcome.ts "cause instanceof StreamBroken
        ? { kind: cause.kind, code: cause.code }" "cause instanceof ProtocolViolation && false
        ? { kind: 'x', code: undefined }"
echo END
