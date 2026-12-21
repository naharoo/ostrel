package io.github.naharoo.ostrel.sdk;

import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.stream.Collectors;

/**
 * The form fields of a client credentials grant, in the order the endpoint reads them. The values
 * are the client's credentials, so only the field names are printed.
 */
final class TokenForm {
  private static final String CLIENT_CREDENTIALS = "client_credentials";
  private static final String JWT_BEARER = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

  private final List<Map.Entry<String, String>> fields;

  private TokenForm(List<Map.Entry<String, String>> fields) {
    this.fields = List.copyOf(fields);
  }

  /** The grant of a client that presents an assertion a platform projected for it. */
  static TokenForm federated(String assertion, Optional<ClientId> clientId) {
    List<Map.Entry<String, String>> fields = new ArrayList<>(assertionFields(assertion));
    clientId.ifPresent(id -> fields.add(Map.entry("client_id", id.value())));
    return new TokenForm(fields);
  }

  /** The grant of a client that presents an assertion it signed itself. */
  static TokenForm privateKeyJwt(String assertion, ClientId clientId) {
    return federated(assertion, Optional.of(clientId));
  }

  /** The grant of a client that presents its own secret. */
  static TokenForm clientSecret(ClientId clientId, String secret) {
    return new TokenForm(
        List.of(
            Map.entry("grant_type", CLIENT_CREDENTIALS),
            Map.entry("client_id", clientId.value()),
            Map.entry("client_secret", secret)));
  }

  private static List<Map.Entry<String, String>> assertionFields(String assertion) {
    return List.of(
        Map.entry("grant_type", CLIENT_CREDENTIALS),
        Map.entry("client_assertion_type", JWT_BEARER),
        Map.entry("client_assertion", assertion));
  }

  List<Map.Entry<String, String>> fields() {
    return fields;
  }

  /** The form as the request body {@code application/x-www-form-urlencoded}. */
  String encoded() {
    return fields.stream()
        .map(field ->
            URLEncoder.encode(field.getKey(), StandardCharsets.UTF_8)
                + "="
                + URLEncoder.encode(field.getValue(), StandardCharsets.UTF_8))
        .collect(Collectors.joining("&"));
  }

  @Override
  public String toString() {
    return fields.stream()
        .map(Map.Entry::getKey)
        .collect(Collectors.joining(", ", "TokenForm[", "]"));
  }
}
