import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { Wait } from '@naharoo/ostrel-sdk/raw';
import { describe, expect, it } from 'vitest';

import { DriverClock } from './clock.js';
import { CommandError, Driver } from './driver.js';
import { ARGUMENTS, unknownArgument } from './vocabulary.js';

const HEARTBEAT = Wait.named('sdk-session-heartbeat');

/**
 * The commands the driver's own switch answers, read from its source: a table copied by hand drifts
 * from the switch, and the drift is invisible until a scenario uses the command that was forgotten.
 */
function dispatched(): Set<string> {
  const source = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'driver.ts'), 'utf8');
  const opened = source.indexOf('async #dispatch(');
  const closed = source.indexOf('unknown_command', opened);
  const body = source.slice(opened, closed);
  const names = [...body.matchAll(/^\s*case '([a-z_]+)':/gm)].map(([, name]) => name ?? '');
  if (names.length === 0) {
    throw new Error('the dispatch switch was not found: this test is reading the wrong thing');
  }
  return new Set(names);
}

async function refusalOf(cmd: string, args: Record<string, unknown>): Promise<CommandError> {
  const driver = new Driver();
  try {
    const answered = await driver.run(cmd, args);
    throw new Error(`${cmd} was answered ${JSON.stringify(answered)}`);
  } catch (error) {
    if (error instanceof CommandError) {
      return error;
    }
    throw error;
  }
}

describe('the arguments a command lists', () => {
  it('names an argument it does not list, with the command that carried it', () => {
    const found = unknownArgument('asleep', { wait: HEARTBEAT.name, begun: 2 });

    expect(found).toContain('`begun`');
    expect(found).toContain('`asleep`');
  });

  it('takes a trace on every command', () => {
    for (const cmd of Object.keys(ARGUMENTS)) {
      expect(unknownArgument(cmd, { trace: {} }), cmd).toBeUndefined();
    }
  });

  it('leaves a command the vocabulary does not name to the dispatcher', () => {
    expect(unknownArgument('not_a_command', { anything: 1 })).toBeUndefined();
  });

  it('has a row for every command the driver dispatches, and no row for anything else', () => {
    expect(new Set(Object.keys(ARGUMENTS))).toEqual(dispatched());
  });

  it('refuses an unknown argument before the command runs', async () => {
    const error = await refusalOf('waits', { of: 'everything' });

    expect(error.body).toMatchObject({ kind: 'argument' });
    expect(JSON.stringify(error.body)).toContain('`of`');
    expect(JSON.stringify(error.body)).toContain('`waits`');
  });
});

describe('a wait settled by what has begun', () => {
  it('counts the timers that began in all, not those asleep now', async () => {
    const clock = new DriverClock();
    const time = clock.time();
    const dropped = new AbortController();

    const first = time.sleepUntil(HEARTBEAT, 10_000, dropped.signal).catch(() => undefined);
    await clock.asleep(HEARTBEAT.name, 1);
    dropped.abort();
    await first;

    expect(clock.waits().asleep[HEARTBEAT.name]).toBeUndefined();

    const second = new AbortController();
    const waiting = time.sleepUntil(HEARTBEAT, 10_000, second.signal).catch(() => undefined);
    const counted = await clock.begun(HEARTBEAT.name, 2);

    expect(counted).toEqual({ asleep: 1, ended: 0 });
    second.abort();
    await waiting;
  });

  it('refuses an asleep that asks for both count and began', async () => {
    const error = await refusalOf('asleep', { wait: HEARTBEAT.name, count: 1, began: 1 });

    expect(error.body).toEqual({
      kind: 'argument',
      message: '`count` and `began` are alternatives',
    });
  });

  it.each([0, -1, 1.5, '2', true, null])('refuses an asleep whose began is %p', async (began) => {
    const error = await refusalOf('asleep', { wait: HEARTBEAT.name, began });

    expect(error.body).toEqual({
      kind: 'argument',
      message: '`began` is a positive whole number',
    });
  });
});
