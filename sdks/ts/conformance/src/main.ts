import { createInterface } from 'node:readline';

import { SDK_NAME, SDK_VERSION } from '@naharoo/ostrel-sdk/raw';

import { CommandError, Driver, type Arguments, type Json } from './driver.js';

function send(line: Json): void {
  process.stdout.write(`${JSON.stringify(line)}\n`);
}

function errorOf(error: unknown): Json {
  if (error instanceof CommandError) {
    return error.body;
  }
  const message = error instanceof Error ? `${error.name}: ${error.message}` : String(error);
  return { kind: 'internal', message };
}

function parse(line: string): { id: string; cmd: string; args: Arguments } | undefined {
  let value: unknown;
  try {
    value = JSON.parse(line);
  } catch {
    process.stderr.write(`the runner sent a line that is no JSON: ${line}\n`);
    return undefined;
  }
  if (typeof value !== 'object' || value === null) {
    process.stderr.write(`the runner sent a line that is no object: ${line}\n`);
    return undefined;
  }
  const { id, cmd, ...args } = value as Record<string, unknown>;
  if (typeof id !== 'string' || typeof cmd !== 'string') {
    process.stderr.write(`the runner sent a line without a string id and cmd: ${line}\n`);
    return undefined;
  }
  return { id, cmd, args };
}

const driver = new Driver();
const lines = createInterface({ input: process.stdin });
send({ ready: true, sdk: `${SDK_NAME}/${SDK_VERSION}` });

lines.on('line', (line) => {
  const command = parse(line);
  if (command === undefined) {
    return;
  }
  const { id, cmd, args } = command;
  if (cmd === 'quit') {
    lines.close();
    process.exit(0);
  }
  driver.run(cmd, args).then(
    (ok) => {
      send({ id, ok });
    },
    (error: unknown) => {
      send({ id, err: errorOf(error) });
    },
  );
});
