import { describe, expect, it } from 'vitest';

import { bounded } from './testing/bounded.js';
import { ManualTime } from './testing/manual-time.js';
import { Elapsed, RUNTIME_TIME, Wait, waits } from './time.js';

const TEST_WAIT = Wait.named('sdk-token-request');
const OTHER_WAIT = Wait.named('sdk-detach-grace');

describe('the manual time', () => {
  it('stands still until it is advanced', () => {
    const manual = new ManualTime();
    expect(manual.time().now()).toBe(0);
    manual.advance(250);
    expect(manual.time().now()).toBe(250);
  });

  it('counts a sleeper asleep from its start until the clock reaches it', async () => {
    const manual = new ManualTime();
    const time = manual.time();
    expect(manual.asleep(TEST_WAIT)).toBe(0);
    const done = time.sleep(TEST_WAIT, 100);
    expect(manual.asleep(TEST_WAIT)).toBe(1);
    expect(manual.due(TEST_WAIT)).toEqual([100]);
    manual.advance(99);
    expect(manual.asleep(TEST_WAIT)).toBe(1);
    manual.advance(1);
    expect(manual.asleep(TEST_WAIT)).toBe(0);
    await bounded('the sleep to end', done);
  });

  it('keeps the waits apart', () => {
    const manual = new ManualTime();
    const time = manual.time();
    void time.sleep(TEST_WAIT, 10);
    void time.sleep(OTHER_WAIT, 20);
    expect(manual.asleep(TEST_WAIT)).toBe(1);
    expect(manual.asleep(OTHER_WAIT)).toBe(1);
  });

  it('ends a sleep for no time at once and never counts it asleep', async () => {
    const manual = new ManualTime();
    await bounded('the sleep to end', manual.time().sleep(TEST_WAIT, 0));
    expect(manual.asleep(TEST_WAIT)).toBe(0);
    expect(manual.started(TEST_WAIT)).toBe(1);
  });

  it('does not count a sleeper whose signal was aborted, and does not wake it as ended', async () => {
    const manual = new ManualTime();
    const stop = new AbortController();
    const outcome = manual
      .time()
      .sleep(TEST_WAIT, 100, stop.signal)
      .then(
        () => 'ended',
        () => 'aborted',
      );
    expect(manual.asleep(TEST_WAIT)).toBe(1);
    stop.abort();
    expect(manual.asleep(TEST_WAIT)).toBe(0);
    expect(await bounded('the sleep to settle', outcome)).toBe('aborted');
  });

  it('counts a sleeper it already woke as not asleep, so a later check cannot pass on a stale count', () => {
    const manual = new ManualTime();
    void manual.time().sleep(TEST_WAIT, 10);
    manual.advance(10);
    expect(manual.asleep(TEST_WAIT)).toBe(0);
    expect(manual.started(TEST_WAIT)).toBe(1);
  });

  it('completes untilAsleep once the count is reached, and not before', async () => {
    const manual = new ManualTime();
    const reached = manual.untilAsleep(TEST_WAIT, 1);
    let early = true;
    void reached.then(() => {
      early = false;
    });
    await Promise.resolve();
    expect(early).toBe(true);
    void manual.time().sleep(TEST_WAIT, 5);
    await bounded('the sleeper to be counted', reached);
  });

  it('completes untilAsleep at once when the count already holds', async () => {
    const manual = new ManualTime();
    await bounded('a count of none', manual.untilAsleep(TEST_WAIT, 0));
  });

  it('reads the wall from its own start and moves it with the clock', () => {
    const manual = new ManualTime();
    const first = manual.time().wallMs();
    manual.advance(1000);
    expect(manual.time().wallMs()).toBe(first + 1000);
  });

  it('lets the wall be set apart from the monotonic reading', () => {
    const manual = new ManualTime();
    manual.setWall(5000);
    expect(manual.time().wallMs()).toBe(5000);
    expect(manual.time().now()).toBe(0);
  });
});

describe('a timeout', () => {
  it('gives the answer of the work when it comes first, and puts its sleeper out', async () => {
    const manual = new ManualTime();
    const answer = await bounded(
      'the answer',
      manual.time().timeout(TEST_WAIT, 100, () => Promise.resolve('answer')),
    );
    expect(answer).toBe('answer');
    expect(manual.asleep(TEST_WAIT)).toBe(0);
  });

  it('fails with Elapsed when the limit comes first, and aborts the work', async () => {
    const manual = new ManualTime();
    let seen: AbortSignal | undefined;
    const running = manual
      .time()
      .timeout(TEST_WAIT, 100, (signal) => {
        seen = signal;
        return new Promise<string>(() => undefined);
      })
      .catch((error: unknown) => error);
    manual.advance(100);
    expect(await bounded('the timeout', running)).toEqual(new Elapsed(TEST_WAIT));
    expect(seen?.aborted).toBe(true);
  });

  it('does not fail one tick before the limit', async () => {
    const manual = new ManualTime();
    const running = manual.time().timeout(
      TEST_WAIT,
      100,
      () =>
        new Promise<string>((r) => {
          setImmediate(() => {
            r('late');
          });
        }),
    );
    manual.advance(99);
    expect(await bounded('the work', running)).toBe('late');
  });

  it('passes the failure of the work through', async () => {
    const manual = new ManualTime();
    const failure = await manual
      .time()
      .timeout(TEST_WAIT, 100, () => Promise.reject(new Error('boom')))
      .catch((error: unknown) => error);
    expect(failure).toEqual(new Error('boom'));
    expect(manual.asleep(TEST_WAIT)).toBe(0);
  });
});

describe('the runtime time', () => {
  it('fails an aborted sleep with a reason that is no error as a plain error', async () => {
    const stop = new AbortController();
    const sleeping = RUNTIME_TIME.sleep(TEST_WAIT, 3_600_000, stop.signal).catch((e: unknown) => e);
    stop.abort('enough');
    expect(await bounded('the sleep', sleeping)).toEqual(new Error('the wait was aborted'));
  });

  it('reads a monotonic moment that does not go back', () => {
    const first = RUNTIME_TIME.now();
    expect(RUNTIME_TIME.now()).toBeGreaterThanOrEqual(first);
  });

  it('reads the wall near the system clock', () => {
    expect(Math.abs(RUNTIME_TIME.wallMs() - Date.now())).toBeLessThan(5000);
  });

  it('ends a sleep of a millisecond', async () => {
    await bounded('the sleep', RUNTIME_TIME.sleep(TEST_WAIT, 1));
  });

  it('settles an aborted sleep as aborted', async () => {
    const stop = new AbortController();
    const sleeping = RUNTIME_TIME.sleep(TEST_WAIT, 3_600_000, stop.signal).catch((e: unknown) => e);
    stop.abort();
    expect(await bounded('the sleep', sleeping)).toBeInstanceOf(Error);
  });

  it('fails a sleep whose signal was aborted before it began', async () => {
    const failure = await RUNTIME_TIME.sleep(TEST_WAIT, 100, AbortSignal.abort()).catch(
      (e: unknown) => e,
    );
    expect(failure).toBeInstanceOf(Error);
  });
});

describe('the names of the waits of a responder, which the scenarios of the conformance suite sleep on', () => {
  it.each([
    ['drain', waits.drain, 'sdk-session-drain'],
    ['settle', waits.settle, 'sdk-session-settle'],
    ['resultRetry', waits.resultRetry, 'sdk-session-result-retry'],
    ['progress', waits.progress, 'sdk-session-progress'],
  ])('names the wait of %s as the other sdks do', (_what, wait, name) => {
    expect(wait.name).toBe(name);
  });
});
