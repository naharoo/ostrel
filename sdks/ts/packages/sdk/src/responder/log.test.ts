import { afterEach, describe, expect, it, vi } from 'vitest';

import { consoleLog } from './log.js';

afterEach(() => {
  vi.restoreAllMocks();
});

describe('the default log of a responder', () => {
  it('writes a warning and an error to the console and keeps quiet about the rest', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    const error = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    consoleLog.write('debug', 'd');
    consoleLog.write('info', 'i');
    consoleLog.write('warn', 'w');
    consoleLog.write('error', 'e');
    expect(warn.mock.calls).toEqual([['ostrel: w']]);
    expect(error.mock.calls).toEqual([['ostrel: e']]);
  });
});
