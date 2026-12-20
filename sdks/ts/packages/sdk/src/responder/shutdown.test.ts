import { describe, expect, it } from 'vitest';

import { bounded } from '../testing/bounded.js';
import { ManualTime } from '../testing/manual-time.js';
import { Shutdown } from './shutdown.js';

describe('a shutdown of the responder', () => {
  it('is never requested where there is no signal to ask for it', () => {
    const manual = new ManualTime();
    const shutdown = new Shutdown(undefined, 30_000, manual.time());
    expect(shutdown.requestedAtMs).toBeUndefined();
    expect(shutdown.deadlineMs()).toBeUndefined();
  });

  it('is requested at the moment the signal aborts, and the longest drain timeout counts from there', async () => {
    const manual = new ManualTime();
    const stop = new AbortController();
    const shutdown = new Shutdown(stop.signal, 30_000, manual.time());
    manual.advance(700);
    const woken: string[] = [];
    shutdown.onRequested(() => {
      woken.push('first');
    });
    stop.abort();
    manual.advance(5_000);
    await bounded('the request', shutdown.requested());
    expect(shutdown.requestedAtMs).toBe(700);
    expect(shutdown.deadlineMs()).toBe(30_700);
    expect(woken).toEqual(['first']);
  });

  it('is requested at once where the signal had aborted already', async () => {
    const manual = new ManualTime();
    manual.advance(40);
    const stop = new AbortController();
    stop.abort();
    const shutdown = new Shutdown(stop.signal, 0, manual.time());
    await bounded('the request', shutdown.requested());
    expect(shutdown.requestedAtMs).toBe(40);
    expect(shutdown.deadlineMs()).toBe(40);
  });

  it('tells a listener it is requested once, and never one that came after', () => {
    const manual = new ManualTime();
    const stop = new AbortController();
    const shutdown = new Shutdown(stop.signal, 1, manual.time());
    const told: string[] = [];
    shutdown.onRequested(() => {
      told.push('early');
    });
    stop.abort();
    shutdown.onRequested(() => {
      told.push('late');
    });
    expect(told).toEqual(['early']);
  });
});
