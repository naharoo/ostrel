package io.github.naharoo.ostrel.sdk;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Optional;
import java.util.SortedMap;
import java.util.TreeMap;

/**
 * The handlers of the ops of one contract, with the contract they were generated from, which a
 * registration names the ops of. A generated stub builds one from the handler interface a service's
 * author implemented. Handlers are immutable.
 */
public final class Handlers {
  private final byte[] descriptorSet;
  private final ContentHash contentHash;
  private final SortedMap<OpId, HandlerEntry> byOp;

  private Handlers(
      byte[] descriptorSet, ContentHash contentHash, SortedMap<OpId, HandlerEntry> byOp) {
    this.descriptorSet = descriptorSet;
    this.contentHash = contentHash;
    this.byOp = byOp;
  }

  /**
   * The handlers of the contract whose canonical descriptor set is {@code descriptorSet} and whose
   * content hash is {@code contentHash}.
   *
   * @param contentHash the content hash of the descriptor set
   * @param descriptorSet the canonical descriptor set
   * @param entries one entry per op
   * @return the handlers
   * @throws HandlersException if the hash is none, no entry is given or an op is handled twice
   */
  public static Handlers forContract(
      String contentHash, byte[] descriptorSet, HandlerEntry... entries) {
    ContentHash hash;
    try {
      hash = ContentHash.parse(contentHash);
    } catch (IllegalArgumentException unreadable) {
      throw new HandlersException(
          HandlersException.Kind.CONTENT_HASH_UNREADABLE,
          "the content hash of the contract is unreadable: " + unreadable.getMessage());
    }
    if (entries.length == 0) {
      throw new HandlersException(
          HandlersException.Kind.NO_HANDLERS, "no handler is given to serve");
    }
    SortedMap<OpId, HandlerEntry> byOp = new TreeMap<>();
    for (HandlerEntry entry : entries) {
      add(byOp, entry);
    }
    return new Handlers(descriptorSet.clone(), hash, byOp);
  }

  /**
   * The handlers of two services of one contract, served together.
   *
   * @param other the handlers of the other service
   * @return the handlers of both
   * @throws HandlersException if they belong to two contracts or share an op
   */
  public Handlers and(Handlers other) {
    if (!contentHash.equals(other.contentHash)) {
      throw new HandlersException(
          HandlersException.Kind.DIFFERENT_CONTRACTS,
          "the handlers belong to two contracts, `"
              + contentHash
              + "` and `"
              + other.contentHash
              + "`");
    }
    SortedMap<OpId, HandlerEntry> merged = new TreeMap<>(byOp);
    for (HandlerEntry entry : other.byOp.values()) {
      add(merged, entry);
    }
    return new Handlers(descriptorSet, contentHash, merged);
  }

  private static void add(SortedMap<OpId, HandlerEntry> byOp, HandlerEntry entry) {
    if (byOp.putIfAbsent(entry.op(), entry) != null) {
      throw new HandlersException(
          HandlersException.Kind.OP_HANDLED_TWICE, "the op `" + entry.op() + "` has two handlers");
    }
  }

  /** The ops that have a handler, in op id order. */
  List<OpId> ops() {
    return Collections.unmodifiableList(new ArrayList<>(byOp.keySet()));
  }

  Optional<HandlerEntry> handler(OpId op) {
    return Optional.ofNullable(byOp.get(op));
  }

  /** The canonical descriptor set, which no caller changes. */
  byte[] descriptorSet() {
    return descriptorSet;
  }

  ContentHash contentHash() {
    return contentHash;
  }
}
