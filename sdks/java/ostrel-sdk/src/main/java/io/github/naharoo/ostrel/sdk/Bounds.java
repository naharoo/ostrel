package io.github.naharoo.ostrel.sdk;

import java.time.Duration;

/**
 * How long a client waits for a node, and the largest message it takes from one.
 *
 * @param connect how long one attempt to connect may take
 * @param attempt how long one attempt to open a stream, a Session or a unary rpc may take
 * @param sessionOpenStart how long the first attempt to open a Session may take
 * @param sessionOpenCap the longest an attempt to open a Session waits
 * @param maxDecodingMessageBytes the largest message the client decodes from a node
 */
public record Bounds(
    Duration connect,
    Duration attempt,
    Duration sessionOpenStart,
    Duration sessionOpenCap,
    int maxDecodingMessageBytes) {
  /** The default bounds of one attempt to connect. */
  public static final Duration DEFAULT_CONNECT = Duration.ofSeconds(10);

  /** The default bound of one attempt to open a stream, a Session, or a unary rpc. */
  public static final Duration DEFAULT_ATTEMPT = Duration.ofSeconds(10);

  /** The default bound of the first attempt to open a Session. */
  public static final Duration DEFAULT_SESSION_OPEN_START = Duration.ofSeconds(2);

  /** The default cap of the attempts to open a Session. */
  public static final Duration DEFAULT_SESSION_OPEN_CAP = Duration.ofSeconds(10);

  /** The default largest message a client decodes: the node's {@code max_message_bytes} default. */
  public static final int DEFAULT_MAX_DECODING_MESSAGE_BYTES = 32 * 1024 * 1024;

  /**
   * Checks that every wait is above nothing and that the first Session opening is within its cap.
   */
  public Bounds {
    nonZero("connect", connect);
    nonZero("attempt", attempt);
    nonZero("session opening start", sessionOpenStart);
    nonZero("session opening cap", sessionOpenCap);
    if (maxDecodingMessageBytes <= 0) {
      throw nothing("decoding limit");
    }
    if (sessionOpenStart.compareTo(sessionOpenCap) > 0) {
      throw new ConfigException(
          ConfigException.Kind.BOUND_OPENING_ABOVE_CAP,
          "the first attempt to open a Session may wait "
              + sessionOpenStart
              + ", longer than the "
              + sessionOpenCap
              + " no attempt waits more than");
    }
  }

  /**
   * The bounds of a client that changes none.
   *
   * @return the defaults
   */
  public static Bounds defaults() {
    return new Bounds(
        DEFAULT_CONNECT,
        DEFAULT_ATTEMPT,
        DEFAULT_SESSION_OPEN_START,
        DEFAULT_SESSION_OPEN_CAP,
        DEFAULT_MAX_DECODING_MESSAGE_BYTES);
  }

  /**
   * These bounds with another value of this bound.
   *
   * @param connect the bound
   * @return the bounds
   */
  public Bounds withConnect(Duration connect) {
    return new Bounds(connect, attempt, sessionOpenStart, sessionOpenCap, maxDecodingMessageBytes);
  }

  /**
   * These bounds with another value of this bound.
   *
   * @param attempt the bound
   * @return the bounds
   */
  public Bounds withAttempt(Duration attempt) {
    return new Bounds(connect, attempt, sessionOpenStart, sessionOpenCap, maxDecodingMessageBytes);
  }

  /**
   * These bounds with other bounds of opening a Session.
   *
   * @param start the bound of the first attempt
   * @param cap the bound no attempt waits past
   * @return the bounds
   */
  public Bounds withSessionOpen(Duration start, Duration cap) {
    return new Bounds(connect, attempt, start, cap, maxDecodingMessageBytes);
  }

  /**
   * These bounds with another value of this bound.
   *
   * @param bytes the largest message
   * @return the bounds
   */
  public Bounds withMaxDecodingMessageBytes(int bytes) {
    return new Bounds(connect, attempt, sessionOpenStart, sessionOpenCap, bytes);
  }

  private static void nonZero(String name, Duration wait) {
    if (wait.isZero() || wait.isNegative()) {
      throw nothing(name);
    }
  }

  private static ConfigException nothing(String name) {
    return new ConfigException(
        ConfigException.Kind.BOUND_NOTHING,
        "the " + name + " bound is nothing: a client would give up before it began");
  }
}
