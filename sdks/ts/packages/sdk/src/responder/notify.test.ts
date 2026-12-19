import { describe, expect, it } from 'vitest';

import { Notify } from './notify.js';

describe('a wake', () => {
  it('completes the wait that was open', async () => {
    const notify = new Notify();
    const waiting = notify.wait();
    notify.notify();
    await expect(waiting).resolves.toBeUndefined();
  });

  it('is kept when nobody waited, and completes the next wait at once, once', async () => {
    const notify = new Notify();
    notify.notify();
    notify.notify();
    await notify.wait();
    let completed = false;
    const waiting = notify.wait().then(() => {
      completed = true;
    });
    await Promise.resolve();
    expect(completed).toBe(false);
    notify.notify();
    await waiting;
    expect(completed).toBe(true);
  });
});
