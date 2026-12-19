package io.github.naharoo.ostrel.sdk;

import java.net.URI;
import java.net.URISyntaxException;

/**
 * The address of a gateway listener, or of the token endpoint it serves: an absolute {@code http}
 * or {@code https} URI.
 */
public final class Endpoint {
  private static final String TOKEN_PATH = "/oauth2/token";

  private final String text;
  private final boolean tls;
  private final String host;
  private final int port;

  private Endpoint(String text, boolean tls, String host, int port) {
    this.text = text;
    this.tls = tls;
    this.host = host;
    this.port = port;
  }

  /**
   * The endpoint {@code text} names.
   *
   * @param text the endpoint as text
   * @return the endpoint
   */
  public static Endpoint parse(String text) {
    if (text.isEmpty()) {
      throw refused(ConfigException.Kind.ENDPOINT_EMPTY, "an endpoint is empty");
    }
    URI uri;
    try {
      uri = new URI(text);
    } catch (URISyntaxException notAUri) {
      throw refused(ConfigException.Kind.ENDPOINT_MALFORMED, "an endpoint is no uri");
    }
    if (!text.contains("://")) {
      throw refused(
          ConfigException.Kind.ENDPOINT_SCHEME_MISSING,
          "an endpoint must name the scheme `http` or `https`");
    }
    boolean tls =
        switch (uri.getScheme()) {
          case "http" -> false;
          case "https" -> true;
          default ->
              throw refused(
                  ConfigException.Kind.ENDPOINT_SCHEME_UNKNOWN,
                  "`" + uri.getScheme() + "` is no endpoint scheme; use `http` or `https`");
        };
    String host = uri.getHost();
    if (host == null || host.isEmpty()) {
      throw refused(ConfigException.Kind.ENDPOINT_HOST_MISSING, "an endpoint must name a host");
    }
    int port = uri.getPort() >= 0 ? uri.getPort() : (tls ? 443 : 80);
    String path = uri.getRawPath() == null || uri.getRawPath().isEmpty() ? "/" : uri.getRawPath();
    String authority = uri.getRawAuthority();
    return new Endpoint(uri.getScheme() + "://" + authority + path, tls, unbracketed(host), port);
  }

  /**
   * The endpoint as text, as a request names it.
   *
   * @return the text
   */
  public String text() {
    return text;
  }

  /**
   * Whether the connection is TLS, and the gateway's certificate therefore verified.
   *
   * @return whether the gateway's certificate is verified
   */
  public boolean isTls() {
    return tls;
  }

  /**
   * The host to connect to, without the brackets of an IPv6 literal.
   *
   * @return the host, without the brackets of an IPv6 literal
   */
  public String host() {
    return host;
  }

  /**
   * The port to connect to: the one named, else the scheme's own.
   *
   * @return the port named, else the scheme's own
   */
  public int port() {
    return port;
  }

  /**
   * The token endpoint this endpoint serves, which a client uses unless it was given another one.
   *
   * @return the token endpoint
   */
  public Endpoint servingTokens() {
    String base = text.endsWith("/") ? text.substring(0, text.length() - 1) : text;
    return new Endpoint(base + TOKEN_PATH, tls, host, port);
  }

  @Override
  public boolean equals(Object other) {
    return other instanceof Endpoint endpoint && endpoint.text.equals(text);
  }

  @Override
  public int hashCode() {
    return text.hashCode();
  }

  @Override
  public String toString() {
    return text;
  }

  private static String unbracketed(String host) {
    return host.startsWith("[") && host.endsWith("]") ? host.substring(1, host.length() - 1) : host;
  }

  private static ConfigException refused(ConfigException.Kind kind, String message) {
    return new ConfigException(kind, message);
  }
}
