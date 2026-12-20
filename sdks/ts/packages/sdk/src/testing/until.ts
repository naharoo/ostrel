import { GRACE_MS } from './bounded.js';

/** Completes once `holds` is true, looking again after each turn of the event loop; fails with what was waited for after the grace. */
export async function until(awaited: string, holds: () => boolean): Promise<void> {
  const limit = performance.now() + GRACE_MS;
  while (!holds()) {
    if (performance.now() > limit) {
      throw new Error(`waited ${String(GRACE_MS)} ms for ${awaited}`);
    }
    await new Promise<void>((resolve) => {
      setImmediate(resolve);
    });
  }
}
