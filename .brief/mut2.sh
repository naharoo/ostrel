cd /work/sdks/ts
f=packages/sdk/src/backoff.ts
cp $f /tmp/orig.ts
run() { npx vitest run packages/sdk/src/backoff 2>&1 | grep -E "Tests " | head -2; cp /tmp/orig.ts $f; }
python3 - <<'P'
f='packages/sdk/src/backoff.ts'; s=open(f).read(); open(f,'w').write(s.replace("MAX_WINDOW_MS = 10_000","MAX_WINDOW_MS = 20_000"))
P
echo cap; run
python3 - <<'P'
f='packages/sdk/src/backoff.ts'; s=open(f).read(); open(f,'w').write(s.replace("Math.min(this.#draw(window), window)","this.#draw(window)"))
P
echo bound; run
python3 - <<'P'
f='packages/sdk/src/backoff.ts'; s=open(f).read(); open(f,'w').write(s.replace("Math.max(0, ","Math.max(-1, "))
P
echo floor; run
