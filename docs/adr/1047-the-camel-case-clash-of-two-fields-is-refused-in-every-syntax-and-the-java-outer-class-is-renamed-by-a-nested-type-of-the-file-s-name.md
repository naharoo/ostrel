# 1047. The camel-case clash of two fields is refused in every syntax, and the Java outer class is renamed by a nested type of the file's name

- Status: Accepted. Amends [0951](0951-a-java-stub-names-the-messages-by-the-classes-protoc-gives-them-and-lives-in-one-class-per-service-beside-the-class-that-carries-the-descriptor-set.md), [0954](0954-a-name-the-java-typescript-and-python-emitters-cannot-write-legally-is-refused-and-never-changed.md)
- Date: 2026-12-20

## Context

Two rules of the generator were taken from reading `protoc`, and both were wrong in a way no test could show.
`protoc` 28.3 was run on each shape below, with `--java_out`, and the generated files were read.

- **The outer class.** ADR 0951 has the outer class renamed to `<File>OuterClass` where a type of the file has
  the file's camel-cased name, and the generator compared the **top-level** types only. `protoc` compares the
  simple name of every message and enum at **any depth**: `orders.proto` with `message Quote { message Orders
  {} }` gives `OrdersOuterClass.java`, and so does a nested enum, and so does `message A { message B { message
  Orders {} } }`. A stub named a class that does not exist. What `protoc` does not compare: a field, a oneof
  or an enum value of that name leaves the outer class alone (`Fieldname.java`, `Oneofname.java`,
  `Evalue.java`).
- **The camel-case clash.** ADR 0954 and the spec have the plugin refuse, for every language, two fields of
  one message whose camel-case names are the same. Nothing in the plugin checked it: the refusal came from the
  descriptor pool, which checks it for proto3 alone. In proto2 every such pair was accepted, and `protoc`
  writes the accessors of both from one name, telling them apart by appending the field number
  (`getV2Key1`, `getV2Key2`, `getFooBar1`, `getFoo1`), which a stub cannot name.

## Decision

- **The outer class is renamed by any message or enum of the file at any depth, or by a service**, and by
  nothing else.
- **The plugin refuses a camel-case clash itself, in every syntax, with the message the pool gives**, so a
  caller cannot tell which engine refused and the syntax of the file changes nothing. The rule is the pool's,
  which is protobuf's: the underscores are dropped and the rest compared without case. It was read off the
  pool by running it (`ab_c` with `a_bc`, `foo` with `FOO`, `ab` with `a_b` are each refused in proto3), not
  off its source.
- The clash is sought in every message of the request at any depth, because a nested message is a message of
  the contract too.

## Consequences

The rule refuses a little more than `protoc`'s Java accessors collide over: `order_id` beside `orderID` gives
`getOrderId()` and `getOrderID()`, which compile, and is refused all the same, because it is what the
descriptor pool refuses in proto3 and a contract that is read in one syntax and refused in the other is worse
than one refused in both. A contract refused is always better than a stub that does not compile, and renaming
a field is wire-compatible.

## Alternatives considered

- **Modelling `protoc`'s appended field number instead of refusing.** The generator already models it for a
  singular field clashing with a repeated sibling's `List` or `Count`. Rejected for the general clash: the
  accessor a reader of the contract expects is `getV2Key`, and a stub naming `getV2Key1` and `getV2Key2` hides
  the mistake rather than reporting it.
- **Refusing only what Java breaks over.** It would make the refusal depend on the emitter and the syntax, and
  leave the proto3 pool refusing contracts the plugin accepts in proto2.
