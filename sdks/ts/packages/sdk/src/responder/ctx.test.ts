import { inspect } from 'node:util';

import { describe, expect, it } from 'vitest';

import { CALL, madeCtx as made } from '../testing/ctx.js';
import { Attributes } from './attributes.js';
import { CancelledError } from './cancelled-error.js';
import {
  ForwardedToken,
  Identity,
  MAX_PROGRESS_MESSAGE_CHARACTERS,
  describeCancelled,
  type Cancelled,
} from './ctx.js';

describe('what a handler is told of its invocation', () => {
  it('is the call, the attempt and what the node said of both', () => {
    const { ctx } = made({
      idempotencyKey: 'k-1',
      tenant: 'acme',
      attemptDeadlineMs: 1_700_000_003_000,
    });
    expect(ctx.callId).toBe(CALL);
    expect(ctx.attempt).toBe(2);
    expect(ctx.idempotencyKey).toBe('k-1');
    expect(ctx.deadline).toEqual(new Date(1_700_000_005_000));
    expect(ctx.attemptDeadline).toEqual(new Date(1_700_000_003_000));
    expect(ctx.declaredErrors).toEqual(['acme.v1.Gone']);
    expect(ctx.requestType).toBe('acme.v1.Request');
    expect(ctx.responseType).toBe('acme.v1.Response');
    expect(ctx.tenant).toBe('acme');
    expect(ctx.metadata.get('x-k')).toBe('v');
    expect(ctx.client.id).toBe('client-1');
    expect(ctx.client.labels.get('team')).toBe('a');
    expect(ctx.user).toBeUndefined();
    expect(ctx.trace).toBeUndefined();
  });

  it('has no key, attempt deadline, user or forwarded token where the node named none', () => {
    const { ctx } = made();
    expect(ctx.idempotencyKey).toBeUndefined();
    expect(ctx.attemptDeadline).toBeUndefined();
    expect(ctx.forwardedToken).toBeUndefined();
  });

  it('keeps the token of the user it is made for out of everything that prints it', () => {
    const token = new ForwardedToken('secret-jwt');
    expect(token.expose()).toBe('secret-jwt');
    expect(String(token)).toBe('ForwardedToken(<redacted>)');
    expect(inspect(token)).toBe('ForwardedToken(<redacted>)');
    expect(JSON.stringify({ token })).toBe('{"token":"ForwardedToken(<redacted>)"}');
  });
});

describe('the attributes of an identity', () => {
  it('keep the type the node resolved each to, an integer exact whatever its size', () => {
    const attributes = new Attributes(
      new Map([
        ['name', { kind: 'string', value: 'ada' }],
        ['admin', { kind: 'bool', value: true }],
        ['id', { kind: 'int', value: 9_007_199_254_740_993n }],
        ['teams', { kind: 'stringList', value: ['a', 'b'] }],
      ]),
    );
    expect(attributes.size).toBe(4);
    expect(attributes.get('name')?.asString()).toBe('ada');
    expect(attributes.get('admin')?.asBool()).toBe(true);
    expect(attributes.get('id')?.asInt()).toBe(9_007_199_254_740_993n);
    expect(attributes.get('teams')?.asStringList()).toEqual(['a', 'b']);
    expect(attributes.get('missing')).toBeUndefined();
    expect([...attributes.entries()].map(([name]) => name)).toEqual([
      'name',
      'admin',
      'id',
      'teams',
    ]);
  });

  it('answer a value only as the type it has', () => {
    const attributes = new Attributes(
      new Map([
        ['name', { kind: 'string', value: 'ada' }],
        ['admin', { kind: 'bool', value: true }],
        ['id', { kind: 'int', value: 7n }],
        ['teams', { kind: 'stringList', value: ['a'] }],
      ]),
    );
    expect(attributes.get('name')?.asBool()).toBeUndefined();
    expect(attributes.get('name')?.asInt()).toBeUndefined();
    expect(attributes.get('name')?.asStringList()).toBeUndefined();
    expect(attributes.get('admin')?.asString()).toBeUndefined();
    expect(attributes.get('id')?.asBool()).toBeUndefined();
    expect(attributes.get('teams')?.asInt()).toBeUndefined();
    expect(attributes.get('teams')?.asString()).toBeUndefined();
  });

  it('are none for an identity that carries none', () => {
    expect(new Identity('u', new Map(), undefined).attributes).toBeUndefined();
    const some = new Attributes(new Map([['a', { kind: 'bool', value: false }]]));
    expect(new Identity('u', new Map(), some).attributes).toBe(some);
  });
});

describe('the cancellation of an attempt', () => {
  it('is none until the attempt is stopped, and then is the first reason it was stopped for', () => {
    const { ctx, stop } = made();
    expect(ctx.isCancelled).toBe(false);
    expect(ctx.cancellation).toBeUndefined();
    expect(ctx.signal.aborted).toBe(false);
    stop.stop({ kind: 'requested', reason: 'no longer wanted' });
    stop.stop({ kind: 'gone' });
    expect(ctx.isCancelled).toBe(true);
    expect(ctx.cancellation).toEqual({ kind: 'requested', reason: 'no longer wanted' });
    expect(ctx.signal.aborted).toBe(true);
    expect(ctx.signal.reason).toEqual(
      new CancelledError('the call was cancelled: no longer wanted'),
    );
  });

  it('completes the wait of a handler that was already waiting, and one that waits after', async () => {
    const { ctx, stop } = made();
    const waiting = ctx.cancelled();
    stop.stop({ kind: 'deadline_passed' });
    expect(await waiting).toEqual({ kind: 'deadline_passed' });
    expect(await ctx.cancelled()).toEqual({ kind: 'deadline_passed' });
  });

  it('is told to whoever listens, once, and at once to who listens late', () => {
    const { stop } = made();
    const told: Cancelled[] = [];
    stop.onStop((why) => told.push(why));
    stop.stop({ kind: 'drain_timeout' });
    stop.stop({ kind: 'gone' });
    stop.onStop((why) => told.push(why));
    expect(told).toEqual([{ kind: 'drain_timeout' }, { kind: 'drain_timeout' }]);
  });

  it('is reported by a handler with the error the context makes, whatever stopped the attempt', () => {
    const { ctx } = made();
    expect(ctx.cancelledError()).toEqual(
      new CancelledError('the handler stopped because its call was cancelled'),
    );
    expect(ctx.cancelledError()).toBeInstanceOf(CancelledError);
  });

  it.each([
    [{ kind: 'requested', reason: '' }, 'the call was cancelled'],
    [{ kind: 'requested', reason: 'because' }, 'the call was cancelled: because'],
    [{ kind: 'deadline_passed' }, "the attempt's deadline passed"],
    [{ kind: 'gone' }, 'the attempt has ended on the node'],
    [{ kind: 'drain_timeout' }, "the responder's drain timeout passed"],
    [
      { kind: 'stream_ended', code: 'STREAM_INTERRUPTED', detailCode: '' },
      'the node ended the stream: STREAM_INTERRUPTED',
    ],
    [
      { kind: 'stream_ended', code: 'DEADLINE_EXCEEDED', detailCode: 'IDLE' },
      'the node ended the stream: DEADLINE_EXCEEDED (IDLE)',
    ],
    [{ kind: 'session_lost' }, 'the session that carried the stream was lost'],
  ] satisfies [Cancelled, string][])('reads %j as %j', (why, text) => {
    expect(describeCancelled(why)).toBe(text);
  });
});

describe('the progress of a handler', () => {
  it('is kept as the latest report and wakes the session, which takes it once', () => {
    const { ctx, slot, wakes } = made();
    ctx.progress(10, 'reading');
    ctx.progress(undefined, 'still reading');
    expect(wakes.count).toBe(2);
    expect(slot.isWaiting()).toBe(true);
    expect(slot.take()).toEqual({ percent: undefined, message: 'still reading' });
    expect(slot.take()).toBeUndefined();
    expect(slot.isWaiting()).toBe(false);
  });

  it.each([0, 100])('may be %i percent', (percent) => {
    const { ctx, slot } = made();
    ctx.progress(percent, '');
    expect(slot.take()).toEqual({ percent, message: '' });
  });

  it('may fill the longest message exactly, counted in characters', () => {
    const { ctx, slot } = made();
    const message = '\u{1f600}'.repeat(MAX_PROGRESS_MESSAGE_CHARACTERS);
    ctx.progress(1, message);
    expect(slot.take()?.message).toBe(message);
  });

  it.each([
    [101, 'ok', 'a progress of 101 percent is more than 100'],
    [-1, 'ok', 'a progress of -1 percent is no whole number of percent from 0 to 100'],
    [1.5, 'ok', 'a progress of 1.5 percent is no whole number of percent from 0 to 100'],
    [
      1,
      'x'.repeat(MAX_PROGRESS_MESSAGE_CHARACTERS + 1),
      'a progress message of 257 characters is longer than the 256 allowed',
    ],
  ])(
    'drops a report the node would refuse, %s %#, and logs only the first of an invocation',
    (percent, message, why) => {
      const { ctx, slot, wakes, log } = made();
      ctx.progress(percent, message);
      ctx.progress(percent, message);
      expect(slot.take()).toBeUndefined();
      expect(wakes.count).toBe(0);
      expect(log.entries).toEqual([
        {
          level: 'warn',
          message: `a progress report of the call ${CALL} was dropped: ${why}; the reports of this invocation that are refused later are dropped without a log`,
        },
      ]);
    },
  );
});
