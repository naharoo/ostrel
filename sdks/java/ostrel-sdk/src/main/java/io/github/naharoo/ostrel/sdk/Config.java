package io.github.naharoo.ostrel.sdk;

import java.nio.file.Path;
import java.util.Optional;

/**
 * The configuration of one client, with every setting resolved.
 *
 * @param endpoint the gateway a caller reaches
 * @param tokenEndpoint where the client's access tokens come from
 * @param credentials what the client authenticates with
 * @param certificateAuthority the file holding the certificate authority that signed the gateway's
 *     certificate, which replaces the system roots; only a TLS endpoint verifies a certificate at
 *     all
 * @param bounds how long the client waits for a node and the largest message it takes from one
 */
public record Config(
    Endpoint endpoint,
    Endpoint tokenEndpoint,
    Credentials credentials,
    Optional<Path> certificateAuthority,
    Bounds bounds) {
  /**
   * A configuration built in code: the token endpoint is the one the gateway serves, and the roots
   * are the system's.
   *
   * @param endpoint the gateway
   * @param credentials what the client authenticates with
   * @return the configuration
   */
  public static Config of(Endpoint endpoint, Credentials credentials) {
    return new Config(
        endpoint, endpoint.servingTokens(), credentials, Optional.empty(), Bounds.defaults());
  }

  /**
   * The configuration of this process, every setting from its environment variable.
   *
   * @return the configuration
   */
  public static Config fromEnvironment() {
    return Settings.builder().build().resolve(Environment.process());
  }
}
