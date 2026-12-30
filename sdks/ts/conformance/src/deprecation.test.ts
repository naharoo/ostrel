import { afterEach, describe, expect, it, vi } from 'vitest';

import { DeprecationWarnings } from './deprecation.js';

afterEach(() => {
  vi.restoreAllMocks();
});

function written(): string[] {
  const lines: string[] = [];
  vi.spyOn(process.stderr, 'write').mockImplementation((chunk) => {
    lines.push(String(chunk));
    return true;
  });
  return lines;
}

describe('the deprecation warnings of a responder', () => {
  it('counts a warning that says the release is deprecated', () => {
    written();
    const log = new DeprecationWarnings();

    log.write('warn', 'the node serves this sdk release only as deprecated');

    expect(log.count).toBe(1);
  });

  it('counts each warning once', () => {
    written();
    const log = new DeprecationWarnings();

    log.write('warn', 'the node serves this sdk release only as deprecated');
    log.write('warn', 'the node serves this sdk release only as deprecated');

    expect(log.count).toBe(2);
  });

  it('counts an error that says deprecated', () => {
    written();
    const log = new DeprecationWarnings();

    log.write('error', 'deprecated');

    expect(log.count).toBe(1);
  });

  it('does not count a warning that does not say deprecated', () => {
    written();
    const log = new DeprecationWarnings();

    log.write('warn', 'the session could not be re-authenticated');

    expect(log.count).toBe(0);
  });

  it('does not count what is only information or debugging', () => {
    written();
    const log = new DeprecationWarnings();

    log.write('info', 'deprecated');
    log.write('debug', 'deprecated');

    expect(log.count).toBe(0);
  });

  it('writes every line to standard error as it did before it counted', () => {
    const lines = written();
    const log = new DeprecationWarnings();

    log.write('warn', 'deprecated');
    log.write('info', 'other');

    expect(lines).toEqual(['warn: deprecated\n', 'info: other\n']);
  });
});
