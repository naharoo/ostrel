import { describe, expect, it } from 'vitest';

import { OutputLines, untilSaid } from './output.js';

const never = new Promise<string>(() => undefined);
const second = (lines: readonly string[]): string | undefined => lines.find((l) => l === 'two');

describe('the lines of a stream', () => {
  it('are the complete lines of the chunks fed, whatever the chunks cut', () => {
    const output = new OutputLines();
    output.feed('one\ntw');
    expect(output.lines).toEqual(['one']);
    output.feed('o\nthr');
    output.feed('ee\n');
    expect(output.lines).toEqual(['one', 'two', 'three']);
  });

  it('do not include a line whose end has not arrived', () => {
    const output = new OutputLines();
    output.feed('one\ntwo');
    expect(output.lines).toEqual(['one']);
  });

  it('are kept for a listener that attaches after they were said', async () => {
    const output = new OutputLines();
    output.feed('one\ntwo\n');
    await expect(untilSaid([output], second, 'two', 1_000, never)).resolves.toBe('two');
  });

  it('are seen by a listener that waits, once the line it waits for is complete', async () => {
    const output = new OutputLines();
    const waited = untilSaid([output], second, 'two', 60_000, never);
    output.feed('one\ntw');
    output.feed('o');
    output.feed('\n');
    await expect(waited).resolves.toBe('two');
  });

  it('are read across more than one stream', async () => {
    const out = new OutputLines();
    const err = new OutputLines();
    const waited = untilSaid([out, err], second, 'two', 60_000, never);
    out.feed('one\n');
    err.feed('two\n');
    await expect(waited).resolves.toBe('two');
  });

  it('stop being waited on when the stream ends first, and say why', async () => {
    await expect(
      untilSaid([new OutputLines()], second, 'two', 60_000, Promise.resolve('it ended')),
    ).rejects.toThrow('it ended');
  });

  it('stop being waited on when the time is up, and say what was waited for', async () => {
    await expect(untilSaid([new OutputLines()], second, 'the line two', 1, never)).rejects.toThrow(
      'it did not say the line two within 1 ms',
    );
  });

  it('stop being waited on when what looks at them fails, and say how', async () => {
    const output = new OutputLines();
    output.feed('one\n');
    const failing = (): never => {
      throw new Error('it looked wrong');
    };
    await expect(untilSaid([output], failing, 'two', 60_000, never)).rejects.toThrow(
      'it looked wrong',
    );
    const refusing = (): never => {
      throw 'a thing that is no error'; // eslint-disable-line @typescript-eslint/only-throw-error
    };
    await expect(untilSaid([output], refusing, 'two', 60_000, never)).rejects.toThrow(
      'a thing that is no error',
    );
  });

  it('read nothing of a stream there is none of', () => {
    expect(OutputLines.of(null).lines).toEqual([]);
  });
});
