package io.github.naharoo.ostrel.fixtures;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/** The command line both fixtures agree on, read without a dependency. */
final class Arguments {
  private static final String ENDPOINT = "--endpoint";
  private static final String CLIENT_ID = "--client-id";
  private static final String CREDENTIAL = "--secret";
  private static final String GROUP = "--group";
  private static final String EXCHANGE = "--exchange";

  /** What a fixture was given that it cannot serve or call with. */
  static final class Unusable extends Exception {
    private static final long serialVersionUID = 1L;

    Unusable(String message) {
      super(message);
    }
  }

  /** What a responder fixture is told. */
  record Responder(String endpoint, String clientId, String secret, String group) {
    static Responder parse(List<String> given) throws Unusable {
      Map<String, String> read = named(given, List.of(ENDPOINT, CLIENT_ID, CREDENTIAL, GROUP));
      return new Responder(
          read.get(ENDPOINT), read.get(CLIENT_ID), read.get(CREDENTIAL), read.get(GROUP));
    }
  }

  /** What a caller fixture is told. */
  record Caller(String endpoint, String clientId, String secret, String exchange) {
    static Caller parse(List<String> given) throws Unusable {
      Map<String, String> read = named(given, List.of(ENDPOINT, CLIENT_ID, CREDENTIAL, EXCHANGE));
      String exchange = read.get(EXCHANGE);
      if (!Script.EXCHANGES.contains(exchange)) {
        throw new Unusable("`" + exchange + "` is no exchange of the matrix");
      }
      return new Caller(read.get(ENDPOINT), read.get(CLIENT_ID), read.get(CREDENTIAL), exchange);
    }
  }

  private static Map<String, String> named(List<String> given, List<String> wanted)
      throws Unusable {
    Map<String, String> read = new HashMap<>();
    for (int at = 0; at < given.size(); at += 2) {
      String flag = given.get(at);
      if (!wanted.contains(flag)) {
        throw new Unusable("`" + flag + "` is no argument of this fixture");
      }
      if (at + 1 >= given.size()) {
        throw new Unusable("`" + flag + "` was given no value");
      }
      read.put(flag, given.get(at + 1));
    }
    List<String> missing = new ArrayList<>(wanted);
    missing.removeAll(read.keySet());
    if (!missing.isEmpty()) {
      throw new Unusable("these arguments are missing: " + String.join(" ", missing));
    }
    return read;
  }

  private Arguments() {}
}
