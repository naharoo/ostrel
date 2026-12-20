set -u
cd /work/sdks/ts
keep=/tmp/keep; mkdir -p $keep
cp conformance/src/driver.ts conformance/src/clock.ts conformance/src/vocabulary.ts $keep/
restore() { cp $keep/driver.ts $keep/clock.ts $keep/vocabulary.ts conformance/src/; }
play() {
  name=$1
  out=$(npx vitest run --config conformance/vitest.config.ts 2>&1)
  if printf '%s' "$out" | grep -q "Tests .*failed"; then
    echo "CAUGHT  $name -> $(printf '%s' "$out" | grep -oE '[0-9]+ failed' | head -1)"
    printf '%s' "$out" | grep -E "^\s+×" | head -3
  else
    echo "SURVIVED $name"
  fi
  restore
}
# 1: the driver no longer refuses an unknown argument
python3 - <<'PY'
p='conformance/src/driver.ts'; s=open(p).read()
s=s.replace("""    const unknown = unknownArgument(cmd, args);
    if (unknown !== undefined) {
      throw argument(unknown);
    }
""","")
s=s.replace("import { unknownArgument } from './vocabulary.js';","import { unknownArgument as _unused } from './vocabulary.js';\nconst unknownArgument = (): undefined => undefined;\nvoid _unused;")
open(p,'w').write(s)
PY
play "the driver does not refuse an unknown argument"
# 2: began counts what is asleep now instead of what has begun
python3 - <<'PY'
p='conformance/src/clock.ts'; s=open(p).read()
s=s.replace("await this.#until(() => (this.#began.get(name) ?? 0) >= count);",
            "await this.#until(() => this.#asleepCount(name) >= count);")
open(p,'w').write(s)
PY
play "began counts the timers asleep now"
# 3: count and began are no longer alternatives
python3 - <<'PY'
p='conformance/src/driver.ts'; s=open(p).read()
s=s.replace("""    if ('count' in args) {
      throw argument('`count` and `began` are alternatives');
    }
""","")
open(p,'w').write(s)
PY
play "count and began together are accepted"
# 4: a fractional began is accepted
python3 - <<'PY'
p='conformance/src/driver.ts'; s=open(p).read()
s=s.replace("if (typeof begun !== 'number' || !Number.isInteger(begun) || begun < 1) {",
            "if (typeof begun !== 'number') {")
open(p,'w').write(s)
PY
play "a began that is 0, negative or fractional is accepted"
# 5: the table loses a command
python3 - <<'PY'
p='conformance/src/vocabulary.ts'; s=open(p).read()
s=s.replace("  release: ['gate'],\n","")
open(p,'w').write(s)
PY
play "the table loses a command the driver dispatches"
echo "=== restored, confirming green"
npx vitest run --config conformance/vitest.config.ts 2>&1 | grep -E "Tests |Test Files"
