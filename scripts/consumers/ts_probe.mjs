// Preloaded into every run of a TypeScript consumer (`node --import ts_probe.mjs app.js <command> ...`): records, from
// inside the running process, every module Node resolved and loaded and what the process was configured with, and
// writes it when the process ends. What npm planned is not what Node loaded, so the check reads this, and it reads it
// for every command the consumer ran, since a path added by one command alone is invisible to another.
//
// OSTREL_PROBE_DIR names the directory of the reports: <pid>.hooks.jsonl from the hooks, <pid>.json at exit.
import { writeFileSync } from 'node:fs';
import { createRequire, register } from 'node:module';
import { join } from 'node:path';

const directory = process.env['OSTREL_PROBE_DIR'];
if (directory === undefined) {
  throw new Error('OSTREL_PROBE_DIR names no directory for the reports');
}

register('./ts_probe_hooks.mjs', {
  parentURL: import.meta.url,
  data: { file: join(directory, `${process.pid}.hooks.jsonl`) },
});

const require = createRequire(import.meta.url);
process.on('exit', () => {
  writeFileSync(
    join(directory, `${process.pid}.json`),
    JSON.stringify({
      command: process.argv[2] ?? '',
      node_path: process.env['NODE_PATH'] ?? null,
      node_options: process.env['NODE_OPTIONS'] ?? null,
      cache: Object.keys(require.cache),
    }),
  );
});
