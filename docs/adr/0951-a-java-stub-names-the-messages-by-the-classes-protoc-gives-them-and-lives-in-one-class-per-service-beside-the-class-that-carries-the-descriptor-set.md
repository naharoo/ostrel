# 0951. A Java stub names the messages by the classes protoc gives them, and lives in one class per service beside the class that carries the descriptor set

- Status: Accepted. Amended by [1029](1029-the-camel-case-clash-of-two-fields-is-refused-in-every-syntax-and-the-java-outer-class-is-renamed-by-a-nested-type-of-the-file-s-name.md): the outer class is renamed by a nested type of the file's name too
- Date: 2026-12-19

## Context

A Java stub names its request, response and declared-error messages, which protobuf-java generates alongside. Where protobuf-java puts a message depends on options of the file that declares it, which the stub cannot ask: `java_package`, `java_outer_classname` and `java_multiple_files`. [ADR 0950](0950-the-plugin-generates-java-typescript-and-python-each-invocation-takes-the-parameters-of-its-own-language-and-the-ones-with-no-sane-default-are-required.md) leaves where the stub itself goes to the invocation, so the two packages may differ.

## Decision

A message is named by the fully qualified class `protoc` gives it, read from the options of the file that declares it (the contract carries them for every file of its package), by `protoc`'s own rules: the package is the `java_package` option or else the protobuf package; the message is nested in the file's outer class unless `java_multiple_files` makes it a top-level class; the outer class is `java_outer_classname` or else the camel-cased file name (`protoc`'s underscore rule, a digit capitalising the letter after it) with `OuterClass` appended when a message, enum or service of the file has that name; a nested message is reached through every message it is nested in. Nothing is imported, so no class of the contract can collide with a name the stub uses, and the stub package need not be the messages' package.

A contract generates one file per service, named for the service in the stub package (`io/acme/orders/Orders.java`), and one for the descriptor, named for the contract's package (`AcmeOrdersV1Descriptor.java`). A service is a final class holding the op ids, a `Client`, a `Handler` interface and, per op, a declared-error type; the descriptor class holds `CONTENT_HASH`, `REQUIRED_RUNTIME` and the canonical descriptor set as base64 string literals of 96 characters each (a class constant is limited to 65,535 bytes, a static initialiser to 64 KiB of code, which bounds a descriptor set at about 670 KB, far above any contract). A stub class named like a class `protoc` writes in the same package (an outer class that a service is named like, since a service does not rename it) is refused, naming both.

## Consequences

The generated code is long where it names a message, and needs no import to keep right. A project with `java_multiple_files` or its own outer class names works unchanged. The base64 is written by a small encoder in the plugin, tested against the RFC vectors and decoded in the tests, so no dependency is added.
