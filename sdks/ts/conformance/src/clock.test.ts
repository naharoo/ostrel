import { Wait } from '@naharoo/ostrel-sdk/raw';
import { describe, expect, it } from 'vitest';

import { DriverClock } from './clock.js';

const KEEPALIVE = Wait.named('sdk-keepalive-silence');
const BACKOFF = Wait.named('sdk-resubmission-backoff');

/** An answer, with whether it has come: read only after a change that would have brought it, if it were due. */
function flagged<T>(result: Promise<T>): { result: Promise<T>; done: () => boolean } {
  let done = false;
  void result.then(() => {
    done = true;
  });
  return { result, done: () => done };
}

/**
 * Makes a change of the clock that concerns no timer of `BACKOFF`, and returns once an answer of the same kind that
 * was asked after the answers under test has come: every answer that was due at that change came before it.
 */
async function afterAnotherChange(clock: DriverClock): Promise<void> {
  const marker = clock.asleep('sdk-keepalive-silence', 1);
  const timer = sleeping(clock, KEEPALIVE, 1);
  await marker;
  await clock.advance(1);
  await timer.done;
}

function sleeping(clock: DriverClock, wait: Wait, ms: number, signal?: AbortSignal) {
  let ended = false;
  const done = clock.sleepUntil(wait, clock.now() + ms, signal).then(() => {
    ended = true;
  });
  return { done, ended: () => ended };
}

describe('the clock of the driver', () => {
  it('stands still, and its wall reading starts at 2030-01-01T00:00:00Z', () => {
    const clock = new DriverClock();
    expect(clock.now()).toBe(0);
    expect(clock.wallMs()).toBe(Date.parse('2030-01-01T00:00:00Z'));
  });

  it('moves both readings by what it is advanced', async () => {
    const clock = new DriverClock();
    expect(await clock.advance(250)).toBe(250);
    expect(clock.now()).toBe(250);
    expect(clock.wallMs()).toBe(Date.parse('2030-01-01T00:00:00Z') + 250);
  });

  it('has a timer asleep from its first poll until the clock reaches it, and counts it ended then', async () => {
    const clock = new DriverClock();
    const timer = sleeping(clock, KEEPALIVE, 100);
    expect(clock.waits()).toEqual({
      asleep: { 'sdk-keepalive-silence': 1 },
      began: { 'sdk-keepalive-silence': 1 },
      ended: {},
    });
    await clock.advance(99);
    expect(timer.ended()).toBe(false);
    expect(clock.waits().ended).toEqual({});
    await clock.advance(1);
    await timer.done;
    expect(clock.waits()).toEqual({
      asleep: {},
      began: { 'sdk-keepalive-silence': 1 },
      ended: { 'sdk-keepalive-silence': 1 },
    });
  });

  it('begins and ends a timer that is due when it is first polled, and never has it asleep', async () => {
    const clock = new DriverClock();
    await clock.sleepUntil(BACKOFF, 0);
    expect(clock.waits()).toEqual({
      asleep: {},
      began: { 'sdk-resubmission-backoff': 1 },
      ended: { 'sdk-resubmission-backoff': 1 },
    });
  });

  it('forgets a timer that was dropped, and counts it began and never ended', async () => {
    const clock = new DriverClock();
    const stop = new AbortController();
    const timer = sleeping(clock, KEEPALIVE, 100, stop.signal);
    const dropped = expect(timer.done).rejects.toThrow('This operation was aborted');
    stop.abort();
    await dropped;
    expect(clock.waits()).toEqual({
      asleep: {},
      began: { 'sdk-keepalive-silence': 1 },
      ended: {},
    });
    expect(await clock.advance(1_000)).toBe(1_000);
  });

  it('fails a dropped timer with a plain error where the reason of the abort is no error', async () => {
    const clock = new DriverClock();
    const stop = new AbortController();
    const timer = sleeping(clock, KEEPALIVE, 100, stop.signal);
    const dropped = expect(timer.done).rejects.toThrow(new Error('the wait was aborted'));
    stop.abort('enough');
    await dropped;
  });

  it('refuses a timer whose signal is aborted already, and counts it began', async () => {
    const clock = new DriverClock();
    const stop = new AbortController();
    stop.abort(new Error('given up'));
    await expect(clock.sleepUntil(KEEPALIVE, 100, stop.signal)).rejects.toThrow('given up');
    expect(clock.waits().began).toEqual({ 'sdk-keepalive-silence': 1 });
  });

  it('answers asleep once enough timers of the name are asleep, however long ago each began, and not before', async () => {
    const clock = new DriverClock();
    const first = sleeping(clock, BACKOFF, 100);
    const answered = flagged(clock.asleep('sdk-resubmission-backoff', 2));
    await afterAnotherChange(clock);
    expect(answered.done()).toBe(false);
    const second = sleeping(clock, BACKOFF, 200);
    expect(await answered.result).toEqual({ asleep: 2, ended: 0 });
    await clock.advance(200);
    await Promise.all([first.done, second.done]);
  });

  it('answers asleep for timers that began since the last advance when none is asleep, and not after that advance', async () => {
    const clock = new DriverClock();
    await clock.sleepUntil(BACKOFF, 0);
    expect(await clock.asleep('sdk-resubmission-backoff', 1)).toEqual({ asleep: 0, ended: 1 });
    await clock.advance(1);
    const answered = flagged(clock.asleep('sdk-resubmission-backoff', 1));
    await afterAnotherChange(clock);
    expect(answered.done()).toBe(false);
    await clock.sleepUntil(BACKOFF, 0);
    expect(await answered.result).toEqual({ asleep: 0, ended: 2 });
  });

  it('does not answer asleep for the timers that began when one of them is asleep and they are not enough', async () => {
    const clock = new DriverClock();
    const sleeper = sleeping(clock, BACKOFF, 100);
    await clock.sleepUntil(BACKOFF, 0);
    const answered = flagged(clock.asleep('sdk-resubmission-backoff', 2));
    await afterAnotherChange(clock);
    expect(answered.done()).toBe(false);
    const second = sleeping(clock, BACKOFF, 100);
    expect(await answered.result).toEqual({ asleep: 2, ended: 1 });
    await clock.advance(100);
    await Promise.all([sleeper.done, second.done]);
  });

  it('does not count a timer asleep that began after another of its name was reached by an advance', async () => {
    const clock = new DriverClock();
    const timer = sleeping(clock, BACKOFF, 10);
    await clock.advance(10);
    await timer.done;
    expect(clock.waits().asleep).toEqual({});
  });
});
