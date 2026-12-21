/** How long a test waits for a condition before it fails; it decides how long a failure takes to report, never what passes. */
export const GRACE_MS = 10_000;

/** Waits for `condition`, failing with what was waited for when it does not come within `GRACE_MS`. */
export async function bounded<T>(awaited: string, condition: PromiseLike<T>): Promise<T> {
  let timer: NodeJS.Timeout | undefined;
  const expiry = new Promise<never>((_resolve, reject) => {
    timer = setTimeout(() => {
      reject(new Error(`waited ${String(GRACE_MS)} ms for ${awaited}`));
    }, GRACE_MS);
  });
  try {
    return await Promise.race([condition, expiry]);
  } finally {
    clearTimeout(timer);
  }
}
