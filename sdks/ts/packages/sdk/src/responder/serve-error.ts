export type ServeErrorKind =
  | 'handlers'
  | 'registration'
  | 'no_token'
  | 'refused'
  | 'registration_refused'
  | 'one_registration_refused'
  | 'violated'
  | 'stopped_before_ready';

/** Why a responder stopped serving. */
export class ServeError extends Error {
  override readonly name: string = 'ServeError';
  readonly kind: ServeErrorKind;

  constructor(kind: ServeErrorKind, message: string, options?: ErrorOptions) {
    super(message, options);
    this.kind = kind;
  }
}
