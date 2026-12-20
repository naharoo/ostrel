package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import com.sun.net.httpserver.HttpServer;
import java.io.IOException;
import java.io.OutputStream;
import java.net.ConnectException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Base64;
import java.util.List;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.Test;

class ControlPortTest {
  private record Seen(String path, String method, String body, String contentType) {}

  private HttpServer server;
  private final List<Seen> seen = new ArrayList<>();

  @AfterEach
  void stop() {
    if (server != null) {
      server.stop(0);
    }
  }

  private String control(int status, String body) throws IOException {
    server = HttpServer.create(new InetSocketAddress(InetAddress.getLoopbackAddress(), 0), 0);
    server.createContext(
        "/",
        exchange -> {
          byte[] request = exchange.getRequestBody().readAllBytes();
          seen.add(
              new Seen(
                  exchange.getRequestURI().getPath(),
                  exchange.getRequestMethod(),
                  new String(request, StandardCharsets.UTF_8),
                  exchange.getRequestHeaders().getFirst("Content-Type")));
          byte[] reply = body.getBytes(StandardCharsets.UTF_8);
          exchange.sendResponseHeaders(status, reply.length);
          try (OutputStream out = exchange.getResponseBody()) {
            out.write(reply);
          }
        });
    server.start();
    return "http://127.0.0.1:" + server.getAddress().getPort();
  }

  @Test
  void aContractPushedIsThePackageAndItsDescriptorSetInBase64() throws IOException {
    String controlUrl = control(200, "{\"ok\":true,\"revision\":1}");

    new ControlPort(controlUrl).push(new Contract("acme.orders.v1", new byte[] {1, 2, 3}));

    assertEquals(1, seen.size());
    Seen request = seen.get(0);
    assertEquals("/api/v1/contracts:push", request.path());
    assertEquals("POST", request.method());
    assertEquals("application/json", request.contentType());
    assertEquals(
        "{\"package\":\"acme.orders.v1\",\"descriptor_set\":\""
            + Base64.getEncoder().encodeToString(new byte[] {1, 2, 3})
            + "\",\"force\":false}",
        request.body());
  }

  @Test
  void isRefusedWithWhatTheNodeSaidWhereTheNodeDoesNotTakeIt() throws IOException {
    String controlUrl =
        control(
            422, "{\"ok\":false,\"errors\":[{\"path\":\"acme.orders.v1\",\"message\":\"no\"}]}");

    ContractRefused error =
        assertThrows(
            ContractRefused.class,
            () -> new ControlPort(controlUrl).push(new Contract("acme.orders.v1", new byte[0])));

    assertEquals(
        "the node refused the contract `acme.orders.v1` with status 422: "
            + "{\"ok\":false,\"errors\":[{\"path\":\"acme.orders.v1\",\"message\":\"no\"}]}",
        error.getMessage());
    assertEquals(422, error.status());
  }

  @Test
  void aControlPortNobodyAnswersOnRaisesNamingItAndTheCause() {
    ConnectException refusal = new ConnectException("Connection refused");
    ControlPort.Poster refusing =
        (url, body) -> {
          throw refusal;
        };

    ControlPortUnreachableError error =
        assertThrows(
            ControlPortUnreachableError.class,
            () ->
                new ControlPort("http://127.0.0.1:4242", refusing)
                    .push(new Contract("acme.orders.v1", new byte[0])));

    assertEquals(
        "the control port at http://127.0.0.1:4242 cannot be reached: " + refusal,
        error.getMessage());
    assertEquals(refusal, error.getCause());
  }
}
