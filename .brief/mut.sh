cd /work/sdks/ts
f=packages/sdk/src/wire/connection.ts
cp $f /tmp/orig.ts
run() { npx vitest run packages/sdk/src/wire/connection 2>&1 | grep -E "×|Tests " | head -4; cp /tmp/orig.ts $f; }
echo M1 drop refused rule; python3 - <<'P'
f='packages/sdk/src/wire/connection.ts'; s=open(f).read(); s=s.replace(" || reset === REFUSED_STREAM",""); open(f,'w').write(s)
P
run
echo M2 drop unwritten-header rule; python3 - <<'P'
f='packages/sdk/src/wire/connection.ts'; s=open(f).read(); s=s.replace(" || !tap.wroteHeaders(id)",""); open(f,'w').write(s)
P
run
echo M3 drop no-id rule; python3 - <<'P'
f='packages/sdk/src/wire/connection.ts'; s=open(f).read(); s=s.replace("id === undefined || ","false || "); open(f,'w').write(s)
P
run
