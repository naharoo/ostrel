package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.Register;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Collection;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.OptionalInt;
import java.util.TreeMap;
import java.util.function.Predicate;

/**
 * The registrations of a responder, which one Session carries together: what each asks the node
 * for, the credits each has granted, which attempts run for which, and what the node has made of
 * each. They are in the order the program declared them.
 */
final class Registrations {
  /** What the program declared for one registration. */
  record Declared(Draft draft, Handlers handlers) {}

  /** The credits to grant to a registration. */
  record Grant(RegId regId, int credits) {}

  /** When the registration at {@code index} stops waiting for its handlers. */
  record Deadline(int index, Moment due) {}

  /** The contract and group of a registration. */
  record Refused(String contractPackage, GroupName group) {}

  private enum Binding {
    UNBOUND,
    BOUND,
    CONFIRMED
  }

  private static final class Held {
    private final Registration registration;
    private final Map<OpId, HandlerEntry> handlers;
    private final Credits credits;
    private Binding binding = Binding.UNBOUND;
    private RegId regId;

    Held(Registration registration, Map<OpId, HandlerEntry> handlers) {
      this.registration = registration;
      this.handlers = handlers;
      this.credits = new Credits(registration.capacity());
    }

    Register register(String regRef) {
      return registration.toWire(Optional.ofNullable(regId)).toBuilder().setRegRef(regRef).build();
    }
  }

  private final List<Held> held;
  private final Map<AttemptKey, Integer> owners = new HashMap<>();

  private Registrations(List<Held> held) {
    this.held = held;
  }

  /**
   * The reference a registration is answered by: the first keeps the one a lone registration had.
   */
  private static String regRefOf(int index) {
    return index == 0 ? Registration.REG_REF : Registration.REG_REF + "-" + index;
  }

  /**
   * The registrations the program declared, each with the handlers it serves, which are refused
   * unless they are one registration per contract and group. The first registration at fault is
   * refused, named by its position from one; a contract registered twice in a group names both.
   */
  static Registrations of(List<Declared> declared) {
    List<Held> held = new ArrayList<>();
    for (int index = 0; index < declared.size(); index++) {
      Declared next = declared.get(index);
      Registration registration;
      try {
        registration = Registration.of(next.draft(), next.handlers());
      } catch (RegistrationException fault) {
        String group = next.draft().group;
        throw new RegistrationException(
            RegistrationException.Kind.IN_REGISTRATION,
            "registration "
                + (index + 1)
                + (group == null ? "" : " (group `" + group + "`)")
                + ": "
                + fault.getMessage(),
            fault);
      }
      Map<OpId, HandlerEntry> served = new TreeMap<>();
      for (OpId op : registration.ops()) {
        next.handlers().handler(op).ifPresent(entry -> served.put(op, entry));
      }
      for (int earlier = 0; earlier < held.size(); earlier++) {
        Registration before = held.get(earlier).registration;
        if (before.contractPackage().equals(registration.contractPackage())
            && before.group().equals(registration.group())) {
          throw new RegistrationException(
              RegistrationException.Kind.REGISTRATION_REPEATED,
              "the contract `"
                  + registration.contractPackage()
                  + "` is registered twice in the group `"
                  + registration.group()
                  + "`, by registrations "
                  + (earlier + 1)
                  + " and "
                  + (index + 1));
        }
      }
      held.add(new Held(registration, served));
    }
    return new Registrations(held);
  }

  int size() {
    return held.size();
  }

  /** The {@code Register} frames of a node that holds none: every registration forgets its id. */
  List<Register> freshRegisters() {
    for (Held each : held) {
      each.binding = Binding.UNBOUND;
      each.regId = null;
    }
    return registersWhere(binding -> binding == Binding.UNBOUND);
  }

  /** The {@code Register} frames of the registrations a node that resumed the last Session lost. */
  List<Register> unboundRegisters() {
    return registersWhere(binding -> binding == Binding.UNBOUND);
  }

  /** The registrations a node that resumes the last Session re-binds, each named by its id. */
  List<Register> resumed() {
    return registersWhere(binding -> binding != Binding.UNBOUND);
  }

  private List<Register> registersWhere(Predicate<Binding> wanted) {
    List<Register> registers = new ArrayList<>();
    for (int index = 0; index < held.size(); index++) {
      if (wanted.test(held.get(index).binding)) {
        registers.add(held.get(index).register(regRefOf(index)));
      }
    }
    return registers;
  }

  /**
   * The node holds the registration it knows as {@code regRef} under {@code regId}.
   *
   * @return which registration that is, or nothing when none was asked for under that reference
   */
  OptionalInt confirm(String regRef, RegId regId) {
    for (int index = 0; index < held.size(); index++) {
      if (regRefOf(index).equals(regRef)) {
        held.get(index).binding = Binding.CONFIRMED;
        held.get(index).regId = regId;
        return OptionalInt.of(index);
      }
    }
    return OptionalInt.empty();
  }

  boolean allConfirmed() {
    return held.stream().allMatch(each -> each.binding == Binding.CONFIRMED);
  }

  /**
   * A node holds credits per Session: a new one holds none, and has confirmed none of the
   * registrations it is asked to re-bind.
   */
  void newSession() {
    for (Held each : held) {
      each.credits.newSession();
      if (each.binding == Binding.CONFIRMED) {
        each.binding = Binding.BOUND;
      }
    }
  }

  /**
   * The credits to grant each registration now, given the attempts in flight, which count against
   * the registration that took each of them. Nothing is granted until the node holds every
   * registration, so that a refusal of one is known before any invocation of another is served.
   */
  List<Grant> grants(Collection<AttemptKey> inFlight) {
    owners.keySet().retainAll(inFlight);
    List<Grant> grants = new ArrayList<>();
    if (!allConfirmed()) {
      return grants;
    }
    for (int index = 0; index < held.size(); index++) {
      int owner = index;
      int running =
          (int)
              inFlight.stream()
                  .filter(key -> Integer.valueOf(owner).equals(owners.get(key)))
                  .count();
      Held each = held.get(index);
      each.credits
          .nextGrant(running)
          .ifPresent(credits -> grants.add(new Grant(each.regId, credits)));
    }
    return grants;
  }

  /**
   * An invocation used a credit of the registration it names, or of the only registration the
   * responder holds when it names none. A registration the node has not confirmed in this Session
   * holds no credit, so naming one is naming a registration not held.
   *
   * @return which registration that is
   * @throws ChargeException if no registration can be charged
   */
  int charge(Optional<RegId> regId, Optional<AttemptKey> attempt) throws ChargeException {
    int index;
    if (regId.isPresent()) {
      index = -1;
      for (int candidate = 0; candidate < held.size(); candidate++) {
        Held each = held.get(candidate);
        if (each.binding == Binding.CONFIRMED && each.regId.equals(regId.get())) {
          index = candidate;
        }
      }
      if (index < 0) {
        throw ChargeException.unknown(regId.get());
      }
    } else if (held.size() == 1) {
      index = 0;
    } else {
      throw ChargeException.unroutable();
    }
    try {
      held.get(index).credits.invoked();
    } catch (SessionViolation violation) {
      throw ChargeException.unrequested(violation);
    }
    int charged = index;
    attempt.ifPresent(key -> owners.put(key, charged));
    return index;
  }

  /**
   * The handler of {@code op} in the registration at {@code index}, if that registration serves it.
   */
  Optional<HandlerEntry> handler(int index, OpId op) {
    if (index < 0 || index >= held.size()) {
      return Optional.empty();
    }
    return Optional.ofNullable(held.get(index).handlers.get(op));
  }

  boolean holds(RegId regId) {
    return held.stream().anyMatch(each -> regId.equals(each.regId));
  }

  /** The ids the node gave the registrations it holds, in declaration order. */
  List<RegId> regIds() {
    return held.stream().map(each -> each.regId).filter(java.util.Objects::nonNull).toList();
  }

  /** The ids of the registrations the node confirmed in the Session that is open. */
  List<RegId> confirmedIds() {
    return held.stream()
        .filter(each -> each.binding == Binding.CONFIRMED)
        .map(each -> each.regId)
        .toList();
  }

  /** The places of the registrations the node confirmed in the Session that is open. */
  List<Integer> confirmedIndices() {
    List<Integer> indices = new ArrayList<>();
    for (int index = 0; index < held.size(); index++) {
      if (held.get(index).binding == Binding.CONFIRMED) {
        indices.add(index);
      }
    }
    return indices;
  }

  /**
   * When each registration stops waiting for its handlers, once a drain was asked for at {@code
   * asked}.
   */
  List<Deadline> drainDeadlines(Moment asked) {
    List<Deadline> deadlines = new ArrayList<>();
    for (int index = 0; index < held.size(); index++) {
      deadlines.add(new Deadline(index, asked.plus(held.get(index).registration.drainTimeout())));
    }
    return deadlines;
  }

  /** How long a responder that shuts down waits at most: what the one that waits longest does. */
  Duration longestDrainTimeout() {
    return held.stream()
        .map(each -> each.registration.drainTimeout())
        .max(Duration::compareTo)
        .orElse(Duration.ZERO);
  }

  /** The contract and group of the registration the node knows as {@code regRef}. */
  Optional<Refused> refused(String regRef) {
    for (int index = 0; index < held.size(); index++) {
      if (regRefOf(index).equals(regRef)) {
        Registration registration = held.get(index).registration;
        return Optional.of(new Refused(registration.contractPackage(), registration.group()));
      }
    }
    return Optional.empty();
  }

  /** Whether the attempt is one of those taken for a registration among {@code indices}. */
  boolean ownedBy(List<Integer> indices, AttemptKey attempt) {
    Integer owner = owners.get(attempt);
    return owner != null && indices.contains(owner);
  }

  Optional<GroupName> group(int index) {
    if (index < 0 || index >= held.size()) {
      return Optional.empty();
    }
    return Optional.of(held.get(index).registration.group());
  }
}
