package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;

import io.grpc.Metadata;
import io.grpc.Status;
import java.util.ArrayList;
import java.util.List;
import org.junit.jupiter.api.Test;

class InboundTest {
  @Test
  void everyMessageThatArrivedBeforeTheEndIsReadBeforeTheEndWhenTheReaderAsksAfterBoth() {
    Inbound<String> inbound = new Inbound<>(new StreamFacts(), () -> {});
    inbound.onHeaders(new Metadata());
    inbound.onMessage("accepted");
    inbound.onMessage("progress");
    inbound.onClose(Status.UNAVAILABLE.withDescription("gone"), new Metadata());

    List<String> seen = new ArrayList<>();
    StreamEvent<String> event;
    do {
      event = Background.await(inbound.next());
      seen.add(event instanceof StreamEvent.Frame<String> frame ? frame.frame() : "END");
    } while (!(event instanceof StreamEvent.End));

    assertEquals(List.of("accepted", "progress", "END"), seen);
    assertInstanceOf(StreamEvent.End.class, Background.await(inbound.next()));
  }
}
