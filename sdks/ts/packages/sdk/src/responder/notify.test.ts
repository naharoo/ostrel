import { describe, expect, it } from 'vitest';

import { bounded } from '../testing/bounded.js';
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

describe('a wake linked to another', () => {
  it('is passed on, and kept by both when nobody waits', async () => {
    const own = new Notify();
    const other = new Notify();
    own.link(other);
    own.notify();
    await bounded('the linked wake', other.wait());
    await bounded('the own wake', own.wait());
  });

  it('is passed on to the wait that is open on the other', async () => {
    const own = new Notify();
    const other = new Notify();
    own.link(other);
    const waiting = other.wait();
    own.notify();
    await bounded('the linked wait', waiting);
  });
});

describe('a wait given up', () => {
  it('is forgotten, so that the wake that follows is kept for the next wait', async () => {
    const notify = new Notify();
    void notify.wait();
    notify.cancelWait();
    notify.notify();
    await bounded('the kept wake', notify.wait());
  });

  it('is nothing to forget where no wait is open', async () => {
    const notify = new Notify();
    notify.cancelWait();
    notify.notify();
    await bounded('the kept wake', notify.wait());
  });
});
