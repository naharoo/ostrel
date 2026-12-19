import { describeCancelled, type Cancelled } from './ctx.js';

export type IncomingErrorKind =
  'undecodable' | 'out_of_order' | 'item_after_half_close' | 'stopped';

/** Why the caller's items cannot be read on. */
export class IncomingError extends Error {
  override readonly name = 'IncomingError';

  private constructor(
    readonly kind: IncomingErrorKind,
    message: string,
    readonly cancelled?: Cancelled,
  ) {
    super(message);
  }

  static undecodable(source: string): IncomingError {
    return new IncomingError('undecodable', `an item of the caller does not decode: ${source}`);
  }

  static outOfOrder(expected: number, got: number): IncomingError {
    return new IncomingError(
      'out_of_order',
      `the caller's item ${String(got)} came where item ${String(expected)} was due`,
    );
  }

  static itemAfterHalfClose(): IncomingError {
    return new IncomingError(
      'item_after_half_close',
      'the caller sent an item after it half-closed',
    );
  }

  static stopped(why: Cancelled): IncomingError {
    return new IncomingError('stopped', describeCancelled(why), why);
  }
}

export type SendErrorKind = 'stopped' | 'item_too_large' | 'too_many_items';

/** Why an item was not sent. */
export class SendError extends Error {
  override readonly name = 'SendError';

  private constructor(
    readonly kind: SendErrorKind,
    message: string,
    readonly cancelled?: Cancelled,
  ) {
    super(message);
  }

  static stopped(why: Cancelled): SendError {
    return new SendError('stopped', describeCancelled(why), why);
  }

  /** The item is over the op's `max_item_bytes`: the node would end the call `RESPONDER_FAILED` for it, so it is refused before it is written. */
  static itemTooLarge(size: number, limit: number): SendError {
    return new SendError(
      'item_too_large',
      `an item of ${String(size)} bytes is over the ${String(limit)} the op allows`,
    );
  }

  static tooManyItems(limit: number): SendError {
    return new SendError(
      'too_many_items',
      `the op allows ${String(limit)} items and all were sent`,
    );
  }
}
