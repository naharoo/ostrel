package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class CallOptionsTest {
  private static String refusal(Runnable build) {
    return assertThrows(IllegalArgumentException.class, build::run).getMessage();
  }

  @Test
  void noOptionsIsEmptyAndTheSameCarrierEveryTime() {
    CallOptions none = CallOptions.none();

    assertSame(none, CallOptions.none());
    assertEquals(Optional.empty(), none.timeout());
    assertEquals(Optional.empty(), none.onBehalfOf());
    assertEquals(Optional.empty(), none.targetGroup());
    assertEquals(Optional.empty(), none.idempotencyKey());
    assertEquals(Map.of(), none.metadata());
    assertEquals(Optional.empty(), none.onProgress());
  }

  @Test
  void everyOptionTheBuilderIsGivenIsKept() {
    List<ProgressReport> seen = new ArrayList<>();

    CallOptions options =
        CallOptions.builder()
            .timeout(Duration.ofSeconds(5))
            .onBehalfOf("user.jwt")
            .targetGroup("eu")
            .idempotencyKey("k-1")
            .metadata("x-tenant", "acme")
            .onProgress(seen::add)
            .build();

    assertEquals(Optional.of(Duration.ofSeconds(5)), options.timeout());
    assertEquals(Optional.of("user.jwt"), options.onBehalfOf());
    assertEquals(Optional.of("eu"), options.targetGroup());
    assertEquals(Optional.of("k-1"), options.idempotencyKey());
    assertEquals(Map.of("x-tenant", "acme"), options.metadata());
    options
        .onProgress()
        .orElseThrow()
        .accept(new ProgressReport(Optional.empty(), "m", Optional.empty()));
    assertEquals(1, seen.size());
  }

  @Test
  void aKeyNamedEmptyIsKeptSoThatTheOpCanRefuseIt() {
    assertEquals(
        Optional.of(""), CallOptions.builder().idempotencyKey("").build().idempotencyKey());
  }

  @Test
  void aTimeoutMustBeAboveNothing() {
    assertEquals(
        "a timeout must be above nothing, not PT0S",
        refusal(() -> CallOptions.builder().timeout(Duration.ZERO)));
    assertEquals(
        "a timeout must be above nothing, not PT-1S",
        refusal(() -> CallOptions.builder().timeout(Duration.ofSeconds(-1))));
  }

  @Test
  void aTimeoutTheWireCannotCarryIsRefused() {
    assertEquals(
        "a timeout must be at most 315576000000 seconds",
        refusal(() -> CallOptions.builder().timeout(Duration.ofSeconds(315_576_000_001L))));
  }

  @Test
  void aUserTokenIsNotEmptyAndHasNoWhitespace() {
    assertEquals("a user token is empty", refusal(() -> CallOptions.builder().onBehalfOf("")));
    assertEquals(
        "a user token contains whitespace", refusal(() -> CallOptions.builder().onBehalfOf("a b")));
    assertEquals(
        "a user token contains whitespace",
        refusal(() -> CallOptions.builder().onBehalfOf("a\tb")));
  }

  @Test
  void aMetadataNameIsLowercaseOfTheAllowedCharactersAndNotReserved() {
    assertEquals(
        "a metadata name is empty", refusal(() -> CallOptions.builder().metadata("", "v")));
    assertEquals(
        "a metadata name must be lowercase",
        refusal(() -> CallOptions.builder().metadata("X", "v")));
    assertEquals(
        "a metadata name must not contain `/`",
        refusal(() -> CallOptions.builder().metadata("a/b", "v")));
    assertEquals(
        "a metadata name must not contain ` `",
        refusal(() -> CallOptions.builder().metadata("a b", "v")));
  }

  @Test
  void everyNameOstrelKeepsForItselfIsRefused() {
    String reserved = "the name is one Ostrel keeps for itself and never forwards";
    for (String name :
        List.of(
            "authorization",
            "traceparent",
            "tracestate",
            "baggage",
            "ostrel-anything",
            "grpc-timeout")) {
      assertEquals(reserved, refusal(() -> CallOptions.builder().metadata(name, "v")), name);
    }
    CallOptions.builder().metadata("ostrel", "v").metadata("grpcs", "v").metadata("a.b_c-1", "v");
  }

  @Test
  void aNameGivenTwiceKeepsTheLastValue() {
    assertEquals(
        Map.of("x-a", "2"),
        CallOptions.builder().metadata("x-a", "1").metadata("x-a", "2").build().metadata());
  }
}
