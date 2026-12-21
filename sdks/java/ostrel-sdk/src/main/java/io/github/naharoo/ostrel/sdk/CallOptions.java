package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.util.Map;
import java.util.Optional;
import java.util.TreeMap;
import java.util.function.Consumer;

/** What a caller tightens about one call. Every option left out is the op's own policy. */
public final class CallOptions {
  private static final long MAX_TIMEOUT_SECONDS = 315_576_000_000L;
  private static final CallOptions NONE = new Builder().build();
  private static final java.util.List<String> RESERVED_NAMES =
      java.util.List.of("authorization", "traceparent", "tracestate", "baggage");
  private static final java.util.List<String> RESERVED_PREFIXES =
      java.util.List.of("ostrel-", "grpc-");

  private final Optional<Duration> timeout;
  private final Optional<String> onBehalfOf;
  private final Optional<String> targetGroup;
  private final Optional<String> idempotencyKey;
  private final Map<String, String> metadata;
  private final Optional<Consumer<ProgressReport>> onProgress;

  private CallOptions(Builder builder) {
    this.timeout = Optional.ofNullable(builder.timeout);
    this.onBehalfOf = Optional.ofNullable(builder.onBehalfOf);
    this.targetGroup = Optional.ofNullable(builder.targetGroup);
    this.idempotencyKey = Optional.ofNullable(builder.idempotencyKey);
    this.metadata = Map.copyOf(builder.metadata);
    this.onProgress = Optional.ofNullable(builder.onProgress);
  }

  /**
   * The options of a call that tightens nothing.
   *
   * @return the empty carrier
   */
  public static CallOptions none() {
    return NONE;
  }

  /**
   * A builder of options.
   *
   * @return a builder with no option set
   */
  public static Builder builder() {
    return new Builder();
  }

  Optional<Duration> timeout() {
    return timeout;
  }

  Optional<String> onBehalfOf() {
    return onBehalfOf;
  }

  Optional<String> targetGroup() {
    return targetGroup;
  }

  Optional<String> idempotencyKey() {
    return idempotencyKey;
  }

  Map<String, String> metadata() {
    return metadata;
  }

  Optional<Consumer<ProgressReport>> onProgress() {
    return onProgress;
  }

  /** Builds {@link CallOptions}, refusing an option the gateway would refuse at the first call. */
  public static final class Builder {
    private Duration timeout;
    private String onBehalfOf;
    private String targetGroup;
    private String idempotencyKey;
    private final Map<String, String> metadata = new TreeMap<>();
    private Consumer<ProgressReport> onProgress;

    private Builder() {}

    /**
     * How long the call may take in all.
     *
     * @param timeout above nothing and within what the wire carries
     * @return this builder
     * @throws IllegalArgumentException if the timeout is not above nothing or is too long
     */
    public Builder timeout(Duration timeout) {
      if (timeout.isZero() || timeout.isNegative()) {
        throw new IllegalArgumentException("a timeout must be above nothing, not " + timeout);
      }
      if (timeout.toSeconds() > MAX_TIMEOUT_SECONDS) {
        throw new IllegalArgumentException(
            "a timeout must be at most " + MAX_TIMEOUT_SECONDS + " seconds");
      }
      this.timeout = timeout;
      return this;
    }

    /**
     * The end user the call is made for.
     *
     * @param userToken the user's token, not empty and without whitespace
     * @return this builder
     * @throws IllegalArgumentException if the token is empty or contains whitespace
     */
    public Builder onBehalfOf(String userToken) {
      if (userToken.isEmpty()) {
        throw new IllegalArgumentException("a user token is empty");
      }
      if (userToken.chars().anyMatch(Character::isWhitespace)) {
        throw new IllegalArgumentException("a user token contains whitespace");
      }
      this.onBehalfOf = userToken;
      return this;
    }

    /**
     * The group of responders an op that targets one is sent to.
     *
     * @param group the group's name
     * @return this builder
     */
    public Builder targetGroup(String group) {
      this.targetGroup = group;
      return this;
    }

    /**
     * The idempotency key of an op that takes its key in the call's header.
     *
     * @param key the key; an empty one is kept, for the op to refuse
     * @return this builder
     */
    public Builder idempotencyKey(String key) {
      this.idempotencyKey = key;
      return this;
    }

    /**
     * An entry of custom metadata, which a node forwards by its own policy.
     *
     * @param name lowercase of {@code [a-z0-9_.-]} and not a name Ostrel keeps for itself
     * @param value the value
     * @return this builder
     * @throws IllegalArgumentException if the name is not allowed
     */
    public Builder metadata(String name, String value) {
      if (name.isEmpty()) {
        throw new IllegalArgumentException("a metadata name is empty");
      }
      if (name.chars().anyMatch(Character::isUpperCase)) {
        throw new IllegalArgumentException("a metadata name must be lowercase");
      }
      name.chars()
          .filter(character -> !isNameCharacter(character))
          .findFirst()
          .ifPresent(character -> {
            throw new IllegalArgumentException(
                "a metadata name must not contain `"
                    + new String(Character.toChars(character))
                    + "`");
          });
      if (RESERVED_NAMES.contains(name) || RESERVED_PREFIXES.stream().anyMatch(name::startsWith)) {
        throw new IllegalArgumentException(
            "the name is one Ostrel keeps for itself and never forwards");
      }
      metadata.put(name, value);
      return this;
    }

    /**
     * Where the progress the responder reports goes while the call is awaited.
     *
     * @param observer called on the thread awaiting the call, once per distinct report
     * @return this builder
     */
    public Builder onProgress(Consumer<ProgressReport> observer) {
      this.onProgress = observer;
      return this;
    }

    /**
     * The options.
     *
     * @return the immutable carrier
     */
    public CallOptions build() {
      return new CallOptions(this);
    }

    private static boolean isNameCharacter(int character) {
      return (character >= 'a' && character <= 'z')
          || (character >= '0' && character <= '9')
          || character == '-'
          || character == '_'
          || character == '.';
    }
  }
}
