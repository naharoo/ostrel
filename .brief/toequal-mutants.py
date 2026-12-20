import subprocess, shutil, tempfile, filecmp, re, os, sys
os.chdir('/work/sdks/ts/packages')
M = [
 ('M01 failure','sdk/src/outcome.ts',"    quotaLimit: failure.quotaLimit,\n    interruption: interruptionInfo(failure.interruption),","    quotaLimit: failure.quotaLimit,\n    driftField: 1,\n    interruption: interruptionInfo(failure.interruption),"),
 ('M02 response completion','sdk/src/outcome.ts',"return { kind: 'response', payload: frame.payload, executed };","return { kind: 'response', payload: frame.payload, executed, driftField: 1 };"),
 ('M03 declared completion','sdk/src/outcome.ts',"      : { kind: 'declared', error: declaredOf(outcome.appError, executed) };","      : { kind: 'declared', error: declaredOf(outcome.appError, executed), driftField: 1 };"),
 ('M04 snapshot','sdk/src/snapshot.ts',"    cancelRequested: status.cancelRequested,\n","    cancelRequested: status.cancelRequested,\n    driftField: 1,\n"),
 ('M05 raw snapshot','sdk/src/raw-snapshot.ts',"    cancelRequested: snapshot.cancelRequested,\n","    cancelRequested: snapshot.cancelRequested,\n    driftField: 1,\n"),
 ('M06 raw collected','sdk/src/raw-streams.ts',"    branches: collected.branches.map(branchOf),\n","    branches: collected.branches.map(branchOf),\n    driftField: 1,\n"),
 ('M07 raw branch','sdk/src/raw-streams.ts',"    group: branch.responder,\n","    group: branch.responder,\n    driftField: 1,\n"),
 ('M08 credits frame','sdk/src/responder/frames.ts',"        bytes: BigInt(bytes),\n","        bytes: BigInt(bytes) + 1n,\n"),
 ('M09 declared report','sdk/src/responder/reported.ts',"            type: reported.typeName,\n","            type: reported.typeName + '!',\n"),
 ('M10 register frame','sdk/src/responder/registration.ts',"      capacity: this.capacity,\n      descriptorSet","      capacity: this.capacity + 1,\n      descriptorSet"),
 ('M11 hello frame','sdk/src/responder/frames.ts',"        sdkVersion: SDK_VERSION,","        sdkVersion: SDK_VERSION + 'x',"),
 ('M12 node source','testkit/src/node-source.ts',"return { kind: 'binary', path: binary, describe: `OSTREL_BIN=${binary}` };","return { kind: 'binary', path: binary, describe: `OSTREL_BIN=${binary}`, driftField: 1 };"),
 ('M13 control body','testkit/src/control.ts',"      force: false,\n","      force: false,\n      driftField: 1,\n"),
 ('M14 heartbeat frame','sdk/src/responder/frames.ts',"              message: progress.message,\n","              message: progress.message + '!',\n"),
 ('M15 item frame','sdk/src/responder/frames.ts',"seq: BigInt(seq), payload }","seq: BigInt(seq) + 1n, payload }"),
]
def run():
    p = subprocess.run('cd /work/sdks/ts && npx vitest run 2>&1', shell=True, capture_output=True, text=True)
    out = re.sub(r'\x1b\[[0-9;]*m','',p.stdout)
    fails = sorted(set(l.strip()[len('FAIL '):] for l in out.splitlines() if l.strip().startswith('FAIL ')))
    tests = [l for l in out.splitlines() if l.strip().startswith('Tests ')]
    return fails, tests, out
print('START mutants', flush=True)
f, t, out = run()
print('BASE', t, 'fails:', len(f), flush=True)
for x in f: print('  BASEFAIL', x)
base = set(f)
for name, path, old, new in M:
    src = open(path).read()
    assert src.count(old) == 1, (name, 'old not unique/absent', src.count(old))
    tmp = tempfile.mkdtemp(); keep = os.path.join(tmp, 'orig'); shutil.copy(path, keep)
    open(path,'w').write(src.replace(old, new, 1))
    assert open(path).read() != src, (name, 'mutation not applied')
    try:
        f, t, out = run()
    finally:
        shutil.copy(keep, path)
    same = filecmp.cmp(keep, path, shallow=False)
    killed = [x for x in f if x not in base]
    print(f'MUTANT {name} [{path}] tests={t} killed={len(killed)} cmp-identical={same}', flush=True)
    for x in killed: print('   KILL', x)
print('--- git status'); print(subprocess.run('cd /work && git status --porcelain', shell=True, capture_output=True, text=True).stdout or '(clean)')
print('END mutants')
