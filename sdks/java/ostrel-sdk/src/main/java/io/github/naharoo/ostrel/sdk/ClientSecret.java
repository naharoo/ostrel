package io.github.naharoo.ostrel.sdk;

/**
 * The secret of a client that authenticates with one. Never printed.
 *
 * @param secret the secret: not empty
 */
public record ClientSecret(String secret) {
  /** Checks the secret. */
  public ClientSecret {
    if (secret.isEmpty()) {
      throw new ConfigException(
          ConfigException.Kind.CLIENT_SECRET_EMPTY, "a client secret is empty");
    }
  }

  /**
   * The secret {@code secret} holds.
   *
   * @param secret the secret
   * @return the secret
   */
  public static ClientSecret of(String secret) {
    return new ClientSecret(secret);
  }

  /**
   * The secret itself, for the token request that presents it.
   *
   * @return the secret
   */
  public String expose() {
    return secret;
  }

  @Override
  public String toString() {
    return "ClientSecret(<redacted>)";
  }
}
