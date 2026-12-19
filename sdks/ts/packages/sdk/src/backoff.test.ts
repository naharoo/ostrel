import { describe, expect, it } from 'vitest';

import { ReconnectBackoff } from './backoff.js';

const atTheWindow = new ReconnectBackoff((window) => window);

describe('the wait after a failed stream', () => {
  it.each([
    [1, 100],
    [2, 200],
    [3, 400],
    [4, 800],
    [5, 1_600],
    [6, 3_200],
    [7, 6_400],
    [8, 10_000],
    [9, 10_000],
    [1_000, 10_000],
  ])('has a window that is %i failures wide at %i ms', (failures, window) => {
    expect(atTheWindow.after(failures)).toBe(window);
  });

  it('is drawn from the window, never from beyond it', () => {
    const greedy = new ReconnectBackoff((window) => window * 2);
    expect(greedy.after(1)).toBe(100);
    expect(greedy.after(3)).toBe(400);
  });

  it('is what the draw says below the window', () => {
    expect(new ReconnectBackoff(() => 37).after(5)).toBe(37);
  });

  it('is handed the window of its failures', () => {
    const windows: number[] = [];
    const recording = new ReconnectBackoff((window) => {
      windows.push(window);
      return 0;
    });
    recording.after(2);
    recording.after(4);
    expect(windows).toEqual([200, 800]);
  });

  it('is never negative whatever the draw says', () => {
    expect(new ReconnectBackoff(() => -5).after(1)).toBe(0);
  });

  it.each([0, -1, 1.5, Number.NaN])('is refused for %s failures', (failures) => {
    expect(() => atTheWindow.after(failures)).toThrow(
      new RangeError(`a wait follows at least one failure, not ${String(failures)}`),
    );
  });

  it('is drawn uniformly over its window by default', () => {
    const drawn = Array.from({ length: 200 }, () => ReconnectBackoff.uniform().after(1));
    expect(drawn.every((wait) => Number.isInteger(wait) && wait >= 0 && wait <= 100)).toBe(true);
    expect(new Set(drawn).size).toBeGreaterThan(20);
  });
});
