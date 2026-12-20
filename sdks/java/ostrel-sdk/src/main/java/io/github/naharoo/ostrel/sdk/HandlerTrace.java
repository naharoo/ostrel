package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.Optional;
import java.util.SortedMap;
import java.util.TreeMap;

/**
 * The trace a handler runs in: the trace id of a valid version 00 {@code traceparent}, and the
 * baggage the caller's context carried, decoded.
 */
public final class HandlerTrace {
  private static final String NONE_ID = "0".repeat(32);
  private static final String NO_SPAN = "0".repeat(16);
  private static final String TOKEN_MARKS = "!#$%&'*+-.^_`|~";

  private final Optional<String> traceId;
  private final SortedMap<String, String> baggage;

  private HandlerTrace(Optional<String> traceId, SortedMap<String, String> baggage) {
    this.traceId = traceId;
    this.baggage = Collections.unmodifiableSortedMap(baggage);
  }

  static HandlerTrace none() {
    return new HandlerTrace(Optional.empty(), new TreeMap<>());
  }

  static HandlerTrace of(TraceContext wire) {
    return new HandlerTrace(traceIdOf(wire.getTraceparent()), decodeBaggage(wire.getBaggage()));
  }

  /**
   * The trace id, 32 lower-case hex digits.
   *
   * @return the id, or empty when the invocation carried no valid {@code traceparent}
   */
  public Optional<String> traceId() {
    return traceId;
  }

  /**
   * The baggage of the caller's context, by name.
   *
   * @return the decoded values
   */
  public SortedMap<String, String> baggage() {
    return baggage;
  }

  private static Optional<String> traceIdOf(String traceparent) {
    String[] fields = traceparent.split("-", -1);
    if (fields.length != 4 || !fields[0].equals("00")) {
      return Optional.empty();
    }
    boolean wellFormed =
        lowerHex(fields[1], 32) && lowerHex(fields[2], 16) && lowerHex(fields[3], 2);
    if (!wellFormed || fields[1].equals(NONE_ID) || fields[2].equals(NO_SPAN)) {
      return Optional.empty();
    }
    return Optional.of(fields[1]);
  }

  private static boolean lowerHex(String text, int length) {
    return text.length() == length
        && text.chars().allMatch(c -> (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'));
  }

  private static SortedMap<String, String> decodeBaggage(String header) {
    SortedMap<String, String> members = new TreeMap<>();
    if (header.isEmpty()) {
      return members;
    }
    for (String member : header.split(",", -1)) {
      int semicolon = member.indexOf(';');
      String pair = semicolon < 0 ? member : member.substring(0, semicolon);
      int equals = pair.indexOf('=');
      if (equals < 0) {
        continue;
      }
      String key = pair.substring(0, equals).strip();
      Optional<String> value = percentDecoded(pair.substring(equals + 1).strip());
      if (isToken(key) && value.isPresent()) {
        members.put(key, value.get());
      }
    }
    return members;
  }

  private static boolean isToken(String text) {
    return !text.isEmpty()
        && text.chars()
            .allMatch(c ->
                (c >= '0' && c <= '9')
                    || (c >= 'a' && c <= 'z')
                    || (c >= 'A' && c <= 'Z')
                    || TOKEN_MARKS.indexOf(c) >= 0);
  }

  private static Optional<String> percentDecoded(String text) {
    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
    byte[] input = text.getBytes(StandardCharsets.UTF_8);
    for (int at = 0; at < input.length; at++) {
      if (input[at] == '%') {
        if (at + 2 >= input.length) {
          return Optional.empty();
        }
        int high = Character.digit(input[at + 1], 16);
        int low = Character.digit(input[at + 2], 16);
        if (high < 0 || low < 0) {
          return Optional.empty();
        }
        bytes.write(high * 16 + low);
        at += 2;
      } else {
        bytes.write(input[at]);
      }
    }
    try {
      return Optional.of(
          StandardCharsets.UTF_8
              .newDecoder()
              .onMalformedInput(CodingErrorAction.REPORT)
              .onUnmappableCharacter(CodingErrorAction.REPORT)
              .decode(ByteBuffer.wrap(bytes.toByteArray()))
              .toString());
    } catch (CharacterCodingException notText) {
      return Optional.empty();
    }
  }
}
