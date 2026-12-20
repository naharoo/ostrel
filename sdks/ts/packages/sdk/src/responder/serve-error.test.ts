import { describe, expect, it } from 'vitest';

import { TokenError } from '../token.js';
import { ServeError } from './serve-error.js';

describe('why a responder stopped serving', () => {
  it('is the status of a session the node refused for good', () => {
    const error = ServeError.refused('PERMISSION_DENIED', 'not for you');
    expect(error.kind).toBe('refused');
    expect(error.message).toBe('the node refused the session PERMISSION_DENIED: not for you');
    expect(error.code).toBe('PERMISSION_DENIED');
    expect(error).toBeInstanceOf(ServeError);
  });

  it('carries what the node said about the refusal where a caller can branch on it', () => {
    // The words of the node are chosen to defeat every way of recovering them from the prose: they
    // contain the separator the sentence uses and repeat the sentence's own opening.
    const said = 'the node refused the session: quota exhausted, retry: never';
    const error = ServeError.refused('RESOURCE_EXHAUSTED', said);

    expect(error.code).toBe('RESOURCE_EXHAUSTED');
    expect(error.nodeMessage).toBe(said);
    expect(error.nodeMessage).not.toBe(error.message);
  });

  it('is a token the responder cannot have, with the reason as its cause', () => {
    const cause = TokenError.unreachable('down');
    const error = ServeError.noToken(cause);
    expect(error.kind).toBe('no_token');
    expect(error.message).toBe(
      'the responder has no access token: the token endpoint cannot be reached: down',
    );
    expect(error.cause).toBe(cause);
  });

  it('is a registration the node refused, with the reason and every violation', () => {
    const error = ServeError.registrationRefused('INCOMPATIBLE_CONTRACT', ['a', 'b']);
    expect(error.kind).toBe('registration_refused');
    expect(error.message).toBe('the node refused the registration INCOMPATIBLE_CONTRACT: a, b');
    expect(error.reason).toBe('INCOMPATIBLE_CONTRACT');
    expect(error.violations).toEqual(['a', 'b']);
  });

  it('names the contract and the group where the responder holds several registrations', () => {
    const error = ServeError.oneRegistrationRefused('acme.orders.v1', 'eu', 'GROUP_FULL', ['x']);
    expect(error.kind).toBe('one_registration_refused');
    expect(error.message).toBe(
      'the node refused the registration of `acme.orders.v1` in the group `eu` GROUP_FULL: x',
    );
    expect(error.contract).toBe('acme.orders.v1');
    expect(error.group).toBe('eu');
    expect(error.reason).toBe('GROUP_FULL');
    expect(error.violations).toEqual(['x']);
  });

  it('is a node that broke the protocol of the session', () => {
    const error = ServeError.violated('the node welcomed the session twice');
    expect(error.kind).toBe('violated');
    expect(error.message).toBe(
      'the node broke the session protocol: the node welcomed the session twice',
    );
  });

  it('is a responder that stopped before the node accepted every registration', () => {
    const error = ServeError.stoppedBeforeReady();
    expect(error.kind).toBe('stopped_before_ready');
    expect(error.message).toBe('the responder stopped before the node accepted every registration');
  });

  it('has no detail of a kind it is not', () => {
    const error = ServeError.violated('x');
    expect(error.code).toBeUndefined();
    expect(error.nodeMessage).toBeUndefined();
    expect(error.reason).toBeUndefined();
    expect(error.violations).toBeUndefined();
    expect(error.contract).toBeUndefined();
    expect(error.group).toBeUndefined();
  });
});
