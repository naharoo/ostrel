set -u
cd /work/sdks/ts
npm ci --no-audit --no-fund >/dev/null 2>&1
echo COV-START
npx vitest run --coverage --coverage.reporter=lcov 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -E "Tests |Test Files"
for f in client.ts raw-streams.ts broadcast.ts streaming.ts raw-snapshot.ts ostrel.ts stream-handles.ts completion-result.ts; do
  echo "FILE $f"
  awk -v f="packages/sdk/src/$f" '$0=="SF:"f{on=1;next} /^end_of_record/{on=0} on&&/^DA:/{split($0,a,/[:,]/); if(a[3]==0) print "  line "a[2]" uncovered"} on&&/^BRDA:/{split($0,a,/[:,]/); if(a[5]=="0"||a[5]=="-") print "  branch line "a[2]" block "a[3]" "a[4]" uncovered"} on&&/^FNDA:0/{print "  "$0}' coverage/lcov.info
done
echo END
