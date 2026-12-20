import type { TokenError } from '../token.js';

export type ServeErrorKind =
  | 'handlers'
  | 'registration'
  | 'no_token'
  | 'refused'
  | 'registration_refused'
  | 'one_registration_refused'
  | 'violated'
  | 'stopped_before_ready';

interface Detail {
  readonly code?: string;
  readonly nodeMessage?: string;
  readonly reason?: string;
  readonly violations?: readonly string[];
  readonly contract?: string;
  readonly group?: string;
}

/** Why a responder stopped serving. */
export class ServeError extends Error {
  override readonly name: string = 'ServeError';
  readonly kind: ServeErrorKind;
  /** The status a node refused the session with. */
  readonly code: string | undefined;
  /**
   * What the node said about the refusal, as it said it; `message` is the sentence built from it,
   * which no caller should take apart to get this back.
   */
  readonly nodeMessage: string | undefined;
  /** Why a node refused a registration. */
  readonly reason: string | undefined;
  readonly violations: readonly string[] | undefined;
  /** The contract of the registration a node refused, where the responder holds several. */
  readonly contract: string | undefined;
  readonly group: string | undefined;

  constructor(kind: ServeErrorKind, message: string, options?: ErrorOptions & Detail) {
    super(message, options);
    this.kind = kind;
    this.code = options?.code;
    this.nodeMessage = options?.nodeMessage;
    this.reason = options?.reason;
    this.violations = options?.violations;
    this.contract = options?.contract;
    this.group = options?.group;
  }

  /** The node refused the session with a status no other attempt would change. */
  static refused(code: string, message: string): ServeError {
    return new ServeError('refused', `the node refused the session ${code}: ${message}`, {
      code,
      nodeMessage: message,
    });
  }

  static noToken(cause: TokenError): ServeError {
    return new ServeError('no_token', `the responder has no access token: ${cause.message}`, {
      cause,
    });
  }

  static registrationRefused(reason: string, violations: readonly string[]): ServeError {
    return new ServeError(
      'registration_refused',
      `the node refused the registration ${reason}: ${violations.join(', ')}`,
      { reason, violations },
    );
  }

  static oneRegistrationRefused(
    contract: string,
    group: string,
    reason: string,
    violations: readonly string[],
  ): ServeError {
    return new ServeError(
      'one_registration_refused',
      `the node refused the registration of \`${contract}\` in the group \`${group}\` ${reason}: ${violations.join(', ')}`,
      { contract, group, reason, violations },
    );
  }

  static violated(violation: string): ServeError {
    return new ServeError('violated', `the node broke the session protocol: ${violation}`);
  }

  /** What only the signal of a responder answers: it stopped before the node accepted every registration. */
  static stoppedBeforeReady(): ServeError {
    return new ServeError(
      'stopped_before_ready',
      'the responder stopped before the node accepted every registration',
    );
  }
}
