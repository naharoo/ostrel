package io.github.naharoo.ostrel.testkit;

import java.io.IOException;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.util.Base64;

/** The control port of a dev node, which takes any token as an admin's. */
final class ControlPort {
  private static final String PUSH_PATH = "/api/v1/contracts:push";
  private static final HttpClient HTTP = HttpClient.newHttpClient();

  private final String controlUrl;
  private final Poster poster;

  ControlPort(String controlUrl) {
    this(controlUrl, ControlPort::post);
  }

  ControlPort(String controlUrl, Poster poster) {
    this.controlUrl = controlUrl;
    this.poster = poster;
  }

  /** Pushes `contract` through this control port, as `ostrel contract push` does. */
  void push(Contract contract) {
    String body =
        "{\"package\":\""
            + escaped(contract.packageName())
            + "\",\"descriptor_set\":\""
            + Base64.getEncoder().encodeToString(contract.descriptorSet())
            + "\",\"force\":false}";
    Answer answer;
    try {
      answer = poster.post(controlUrl + PUSH_PATH, body);
    } catch (IOException failed) {
      throw new ControlPortUnreachableError(controlUrl, failed);
    }
    if (answer.status() != 200) {
      throw new ContractRefused(contract.packageName(), answer.status(), answer.body());
    }
  }

  private static Answer post(String url, String body) throws IOException {
    HttpRequest request =
        HttpRequest.newBuilder(URI.create(url))
            .header("content-type", "application/json")
            .POST(HttpRequest.BodyPublishers.ofString(body))
            .build();
    try {
      HttpResponse<String> response = HTTP.send(request, HttpResponse.BodyHandlers.ofString());
      return new Answer(response.statusCode(), response.body());
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw new IOException(interrupted);
    }
  }

  private static String escaped(String value) {
    return value.replace("\\", "\\\\").replace("\"", "\\\"");
  }

  /** What posting the push to the control port answered. */
  record Answer(int status, String body) {}

  /**
   * Posts a JSON body to the control port; the seam a test replaces to simulate an unreachable
   * port.
   */
  @FunctionalInterface
  interface Poster {
    Answer post(String url, String body) throws IOException;
  }
}
