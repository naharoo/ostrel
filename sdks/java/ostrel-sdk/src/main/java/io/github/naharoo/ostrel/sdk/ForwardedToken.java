package io.github.naharoo.ostrel.sdk;

import java.util.Objects;

/**
 * The token of the end user a call is made for, which an op that forwards it passes on. It is never
 * printed.
 */
public final class ForwardedToken {
  private final String token;

  ForwardedToken(String token) {
    this.token = Objects.requireNonNull(token, "token");
  }

  /**
   * The token itself.
   *
   * @return the token
   */
  public String expose() {
    return token;
  }

  @Override
  public boolean equals(Object other) {
    return other instanceof ForwardedToken same && token.equals(same.token);
  }

  @Override
  public int hashCode() {
    return token.hashCode();
  }

  @Override
  public String toString() {
    return "ForwardedToken(<redacted>)";
  }
}
