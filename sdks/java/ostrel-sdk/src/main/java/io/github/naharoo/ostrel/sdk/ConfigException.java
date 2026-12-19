package io.github.naharoo.ostrel.sdk;

/**
 * Why a client cannot be configured: the first setting found unusable, named by its {@link Kind}.
 */
public final class ConfigException extends RuntimeException {
  private static final long serialVersionUID = 1L;

  /** What was wrong. */
  public enum Kind {
    /** An endpoint is empty. */
    ENDPOINT_EMPTY,
    /** An endpoint is no uri. */
    ENDPOINT_MALFORMED,
    /** An endpoint names no scheme. */
    ENDPOINT_SCHEME_MISSING,
    /** An endpoint names a scheme other than http and https. */
    ENDPOINT_SCHEME_UNKNOWN,
    /** An endpoint names no host. */
    ENDPOINT_HOST_MISSING,
    /** No endpoint was given. */
    ENDPOINT_REQUIRED,
    /** An endpoint variable is no endpoint. */
    ENDPOINT_VARIABLE_MALFORMED,
    /** A variable is set to nothing. */
    VARIABLE_EMPTY,
    /** A client id is empty. */
    CLIENT_ID_EMPTY,
    /** A client id holds whitespace. */
    CLIENT_ID_WHITESPACE,
    /** The client id variable is no client id. */
    CLIENT_ID_VARIABLE_MALFORMED,
    /** The method needs a client id and none was given. */
    CLIENT_ID_REQUIRED,
    /** A client secret is empty. */
    CLIENT_SECRET_EMPTY,
    /** Client_secret needs a secret and none was given. */
    CLIENT_SECRET_REQUIRED,
    /** The authentication method is none the sdk knows. */
    UNKNOWN_AUTH_METHOD,
    /** No method was named and no assertion is projected. */
    NO_AUTH_METHOD,
    /** Private_key_jwt was named and no key was given. */
    PRIVATE_KEY_MISSING,
    /** The key was given as text and as a file. */
    PRIVATE_KEY_TWICE,
    /** The key file cannot be read. */
    PRIVATE_KEY_FILE_UNREADABLE,
    /** The JWK is no key the sdk signs with. */
    PRIVATE_KEY_MALFORMED,
    /** A bound is nothing. */
    BOUND_NOTHING,
    /** The first Session opening may wait longer than the cap. */
    BOUND_OPENING_ABOVE_CAP
  }

  /** What was wrong. */
  private final Kind kind;

  ConfigException(Kind kind, String message) {
    super(message);
    this.kind = kind;
  }

  /**
   * What was wrong.
   *
   * @return the kind
   */
  public Kind kind() {
    return kind;
  }
}
