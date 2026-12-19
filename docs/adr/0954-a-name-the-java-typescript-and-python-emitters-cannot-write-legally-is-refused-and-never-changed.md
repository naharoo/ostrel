# 0954. A name the Java, TypeScript and Python emitters cannot write legally is refused, and never changed

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0081](0081-rust-codegen-protoc-gen-ostrel.md) decision 8 refuses a contract whose names the Rust mapping cannot keep apart, and avoids a Rust keyword with `r#`. The other languages have no raw identifier, and each derives several names from one op (`create`, `createAsync`, `startCreate`, `attachCreate`), which an op named `StartCreate` collides with.

## Decision

The emitters share one check, run before a line is written (`Scope`, `check_variants`). It refuses, naming the elements and the name, in this order: a name that is a **keyword** of the language (`default`, `class`, `def`), a name the stub **already uses** (a runtime type it imports, `handlers`, a member of `Object`), a **clash** with an earlier element's name in the same scope, and two declared errors of an op that become one variant. The Java emitter also refuses a service named `Ops`, `Client` or `Handler`, which its class would declare twice; a service named like one of its own error interfaces; and a message package whose first segment would stand for something else where the stub names a message class in an expression. Only a variable or a type obscures a package, and only in an expression ([JLS 6.4.2](https://docs.oracle.com/javase/specs/jls/se21/html/jls-6.html#jls-6.4.2)): the stub writes `Message.parser()` and `Message.parseFrom(payload)` in expressions, and nowhere else, so the names refused are the parameters `typeName` and `payload`, the types the stub declares or imports, and the classes of `java.lang`. A package starting `com`, `google`, `ostrel`, `request`, `options` or `io` is not hidden, by a field, a method or a type position, and is generated (checked with javac 21). The Python emitter refuses a proto file under a directory named like a Python keyword (`acme/class/v1/orders.proto`), whose module could not be imported; a file named `class.proto` is no keyword, its module being `class_pb2`. A Java accessor is suffixed with an underscore by protoc-java's own rule, on the camel-cased name against its list of nine, so `class_`, `Class` and `serializedSize` are caught. A keyword is refused, not mangled with a suffix: a method a caller cannot find by its op's name is worse than a refusal that says to rename the op. The scopes are those of the language: the top-level classes of a package (the services, the descriptor class and the classes protobuf-java writes there), the methods of a client, the methods of a handler, the nested types of a service, and the records of one op's declared errors.

## Consequences

A contract whose op is named `Default` or `Wait` cannot be generated for Java until the op is renamed, which is the same cost as a keyword in any language that has no escape. The check is one framework with one error type, so a refusal reads the same in every language but for the language's name.
