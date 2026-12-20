set -u
cd /work/sdks/python
keep=/tmp/keeppy; mkdir -p $keep
d=conformance/conformance_driver
cp $d/driver.py $d/clock.py $d/vocabulary.py $keep/
restore() { cp $keep/driver.py $keep/clock.py $keep/vocabulary.py $d/; }
play() {
  out=$(.venv/bin/python -m pytest tests/test_conformance_vocabulary.py tests/test_conformance_clock.py -p no:cacheprovider --no-cov -o addopts="" -q 2>&1)
  if printf '%s' "$out" | grep -qE "[0-9]+ failed"; then
    echo "CAUGHT  $1 -> $(printf '%s' "$out" | grep -oE '[0-9]+ failed' | head -1)"
    printf '%s' "$out" | grep -E "^FAILED" | head -3
  else
    echo "SURVIVED $1"
  fi
  restore
}
python3 - <<'PY'
p='conformance/conformance_driver/driver.py'; s=open(p).read()
s=s.replace("""        unknown = unknown_argument(name, command)
        if unknown is not None:
            raise refusal("argument", unknown)
""","")
open(p,'w').write(s)
PY
play "the driver does not refuse an unknown argument"
python3 - <<'PY'
p='conformance/conformance_driver/clock.py'; s=open(p).read()
s=s.replace("await self._until(lambda: self._began[wait] >= count)",
            "await self._until(lambda: self._asleep_named(wait) >= count)")
open(p,'w').write(s)
PY
play "began counts the timers asleep now"
python3 - <<'PY'
p='conformance/conformance_driver/driver.py'; s=open(p).read()
s=s.replace("""        if "count" in command:
            raise refusal("argument", "`count` and `began` are alternatives")
""","")
open(p,'w').write(s)
PY
play "count and began together are accepted"
python3 - <<'PY'
p='conformance/conformance_driver/driver.py'; s=open(p).read()
s=s.replace('if isinstance(begun, bool) or not isinstance(begun, int) or begun < 1:',
            'if not isinstance(begun, int):')
open(p,'w').write(s)
PY
play "a began that is 0, negative, boolean or fractional is accepted"
python3 - <<'PY'
p='conformance/conformance_driver/vocabulary.py'; s=open(p).read()
s=s.replace('    "release": frozenset({"gate"}),\n','')
open(p,'w').write(s)
PY
play "the table loses a command the driver dispatches"
echo "=== restored, confirming green"
.venv/bin/python -m pytest tests/test_conformance_vocabulary.py tests/test_conformance_clock.py -p no:cacheprovider --no-cov -o addopts="" -q 2>&1 | tail -2
