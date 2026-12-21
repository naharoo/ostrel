package io.github.naharoo.ostrel.sdk;

import java.nio.file.Path;
import java.util.Optional;

/** What a client proves its identity with at the token endpoint. */
public sealed interface Credentials {
  /**
   * An assertion read from {@code assertionFile} at every token request, since a platform
   * reprojects it.
   *
   * @param assertionFile the file the platform projects the assertion into
   * @param clientId the client, which federation does not need
   */
  record Federation(Path assertionFile, Optional<ClientId> clientId) implements Credentials {}

  /**
   * The client's own secret.
   *
   * @param clientId the client the secret belongs to
   * @param secret the secret
   */
  record ClientSecretCredentials(ClientId clientId, ClientSecret secret) implements Credentials {}

  /**
   * An assertion the client signs with {@code key} at every token request.
   *
   * @param clientId the client that signs
   * @param key the key it signs with
   */
  record PrivateKeyJwt(ClientId clientId, PrivateKey key) implements Credentials {}
}
