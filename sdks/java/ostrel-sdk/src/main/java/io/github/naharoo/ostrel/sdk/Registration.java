package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.Register;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Optional;
import java.util.SortedSet;
import java.util.TreeSet;

/**
 * What a responder asks the node to register it for, checked against the handlers it has before
 * anything is sent: a responder can only narrow what a node sends it, never change what a contract
 * means. The ops are in op id order, which is the order they are sent in.
 */
final class Registration {
  /** The reference a responder correlates the answer to its first registration by. */
  static final String REG_REF = "registration";

  private final String contractPackage;
  private final GroupName group;
  private final List<OpId> ops;
  private final int capacity;
  private final InstanceLabels labels;
  private final Duration drainTimeout;
  private final byte[] descriptorSet;
  private final ContentHash contentHash;

  private Registration(
      String contractPackage,
      GroupName group,
      List<OpId> ops,
      int capacity,
      InstanceLabels labels,
      Duration drainTimeout,
      Handlers handlers) {
    this.contractPackage = contractPackage;
    this.group = group;
    this.ops = ops;
    this.capacity = capacity;
    this.labels = labels;
    this.drainTimeout = drainTimeout;
    this.descriptorSet = handlers.descriptorSet();
    this.contentHash = handlers.contentHash();
  }

  /**
   * Checks what the builder was given against the handlers.
   *
   * @throws RegistrationException with the first fault, checked in the order group, capacity, ops,
   *     labels
   */
  static Registration of(Draft draft, Handlers handlers) {
    if (draft.group == null) {
      throw new RegistrationException(
          RegistrationException.Kind.GROUP_MISSING,
          "a responder serves in a group, and none was named");
    }
    GroupName group;
    try {
      group = GroupName.parse(draft.group);
    } catch (IllegalArgumentException unreadable) {
      throw new RegistrationException(
          RegistrationException.Kind.GROUP,
          "`" + draft.group + "` is no group name: " + unreadable.getMessage());
    }
    if (draft.capacity == null) {
      throw new RegistrationException(
          RegistrationException.Kind.CAPACITY_MISSING,
          "a responder needs a capacity, and none was set");
    }
    int capacity = draft.capacity;
    if (capacity <= 0) {
      throw new RegistrationException(
          RegistrationException.Kind.CAPACITY,
          "the capacity is no capacity: a capacity of "
              + (capacity == 0 ? "zero" : Integer.toString(capacity))
              + " serves no invocation");
    }
    List<OpId> ops = draft.only == null ? handlers.ops() : narrowed(draft.only, handlers);
    String contract = ops.get(0).contractPackage();
    for (OpId op : ops) {
      if (!op.contractPackage().equals(contract)) {
        throw new RegistrationException(
            RegistrationException.Kind.OPS_OF_TWO_CONTRACTS,
            "the ops of one registration belong to two contracts, `"
                + contract
                + "` and `"
                + op.contractPackage()
                + "`");
      }
    }
    return new Registration(
        contract,
        group,
        ops,
        capacity,
        InstanceLabels.declared(draft.labels),
        draft.drainTimeout,
        handlers);
  }

  /** The ops `only` names, which must each have a handler and be named once. */
  private static List<OpId> narrowed(List<String> only, Handlers handlers) {
    if (only.isEmpty()) {
      throw new RegistrationException(RegistrationException.Kind.OPS_EMPTY, "`only` names no op");
    }
    SortedSet<OpId> ops = new TreeSet<>();
    for (String text : only) {
      OpId op;
      try {
        op = OpId.parse(text);
      } catch (IllegalArgumentException unreadable) {
        throw new RegistrationException(
            RegistrationException.Kind.OP_UNREADABLE,
            "`" + text + "` is no op id: " + unreadable.getMessage());
      }
      if (handlers.handler(op).isEmpty()) {
        throw new RegistrationException(
            RegistrationException.Kind.OP_NOT_HANDLED, "the handlers serve no op `" + op + "`");
      }
      if (!ops.add(op)) {
        throw new RegistrationException(
            RegistrationException.Kind.OP_LISTED_TWICE, "`only` names the op `" + op + "` twice");
      }
    }
    return Collections.unmodifiableList(new ArrayList<>(ops));
  }

  String contractPackage() {
    return contractPackage;
  }

  GroupName group() {
    return group;
  }

  /** The ops the responder serves, in op id order. */
  List<OpId> ops() {
    return ops;
  }

  int capacity() {
    return capacity;
  }

  Duration drainTimeout() {
    return drainTimeout;
  }

  /**
   * The {@code Register} frame, which names the registration by {@code regId} when a resume keeps
   * it.
   */
  Register toWire(Optional<RegId> regId) {
    Register.Builder register =
        Register.newBuilder()
            .setRegRef(REG_REF)
            .setRegId(regId.map(RegId::value).orElse(""))
            .setGroup(group.value())
            .setCapacity(capacity)
            .setDescriptorSet(ByteString.copyFrom(descriptorSet))
            .setDescriptorHash(contentHash.value());
    ops.forEach(op -> register.addOps(op.toString()));
    labels.asMap().forEach(register::putLabels);
    return register.build();
  }
}
