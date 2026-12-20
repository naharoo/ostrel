package io.github.naharoo.ostrel.sdk;

/** How a client authenticates at the token endpoint. */
public enum AuthMethod {
  /** A client assertion a platform projects into a file, which a trusted external issuer signed. */
  FEDERATION("federation"),
  /** The client's own secret. */
  CLIENT_SECRET("client_secret"),
  /** An assertion the client signs with its own key. */
  PRIVATE_KEY_JWT("private_key_jwt");

  private final String text;

  AuthMethod(String text) {
    this.text = text;
  }

  /**
   * The name the {@code OSTREL_AUTH} variable gives the method.
   *
   * @return the name
   */
  public String text() {
    return text;
  }

  /**
   * The method {@code OSTREL_AUTH} names.
   *
   * @param text the name
   * @return the method
   */
  public static AuthMethod parse(String text) {
    for (AuthMethod method : values()) {
      if (method.text.equals(text)) {
        return method;
      }
    }
    throw new ConfigException(
        ConfigException.Kind.UNKNOWN_AUTH_METHOD,
        "`OSTREL_AUTH` is `"
            + text
            + "`, which is no client authentication method; use `federation`, `client_secret` or `private_key_jwt`");
  }
}
