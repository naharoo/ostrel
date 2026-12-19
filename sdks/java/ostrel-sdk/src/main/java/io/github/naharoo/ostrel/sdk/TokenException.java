package io.github.naharoo.ostrel.sdk;

import java.nio.file.Path;

/** Why a client has no access token. */
final class TokenException extends Exception {
  private static final long serialVersionUID = 1L;

  private static final int SERVER_ERRORS = 500;

  enum Kind {
    ASSERTION_UNREADABLE,
    ASSERTION_NOT_TEXT,
    ASSERTION_EMPTY,
    NO_AUDIENCE,
    ENDPOINT_UNREACHABLE,
    REFUSED,
    UNEXPECTED_STATUS,
    MALFORMED_UNREADABLE,
    MALFORMED_NO_ACCESS_TOKEN,
    MALFORMED_EMPTY_ACCESS_TOKEN,
    MALFORMED_NO_LIFETIME,
    MALFORMED_ZERO_LIFETIME
  }

  private final Kind kind;
  private final int status;

  private TokenException(Kind kind, int status, String message) {
    super(message);
    this.kind = kind;
    this.status = status;
  }

  private static TokenException of(Kind kind, String message) {
    return new TokenException(kind, 0, message);
  }

  static TokenException assertionUnreadable(Path path, String reason) {
    return of(
        Kind.ASSERTION_UNREADABLE,
        "cannot read the client assertion from `" + path + "`: " + reason);
  }

  static TokenException assertionNotText(Path path) {
    return of(Kind.ASSERTION_NOT_TEXT, "the client assertion in `" + path + "` is not text");
  }

  static TokenException assertionEmpty(Path path) {
    return of(Kind.ASSERTION_EMPTY, "the client assertion in `" + path + "` is empty");
  }

  static TokenException noAudience() {
    return of(
        Kind.NO_AUDIENCE,
        "the client signs its assertions for a token endpoint, and was told none");
  }

  static TokenException endpointUnreachable(String detail) {
    return of(Kind.ENDPOINT_UNREACHABLE, "the token endpoint cannot be reached: " + detail);
  }

  static TokenException refused(String detail) {
    return of(Kind.REFUSED, "the token endpoint refused the client's credentials: " + detail);
  }

  static TokenException unexpectedStatus(int status) {
    return new TokenException(
        Kind.UNEXPECTED_STATUS,
        status,
        "the token endpoint answered " + status + ", which is no token response");
  }

  static TokenException malformed(Kind kind, String reason) {
    return of(kind, "the token endpoint's answer is no token response: " + reason);
  }

  Kind kind() {
    return kind;
  }

  /**
   * Whether asking the token endpoint again may be answered differently: it could not be reached,
   * or it failed on its side.
   */
  boolean isTransient() {
    return kind == Kind.ENDPOINT_UNREACHABLE
        || (kind == Kind.UNEXPECTED_STATUS && status >= SERVER_ERRORS);
  }
}
