# 0950. The plugin generates Java, TypeScript and Python, each invocation takes the parameters of its own language, and the ones with no sane default are required

- Status: Accepted. Amends [0081](0081-rust-codegen-protoc-gen-ostrel.md)
- Date: 2026-12-19

## Context

[ADR 0081](0081-rust-codegen-protoc-gen-ostrel.md) decision 9 made `lang=java|ts|python` a refusal, "this release generates no `java` stubs", and decision 10 made `rust_messages_path` required because no path is right for everyone. [Spec §30.8](../spec/30-sdks-codegen.md) lists `java_package`, `ts_import_extension` and `python_package` without defaults or whether they are required. The plugin's other half, the message types, is each language's standard generator's: protobuf-java, `@bufbuild/protobuf` v2 and the official `protobuf` package, which the user runs alongside.

## Decision

`lang=java|ts|python` are generated; the refusal is gone. A parameter string parses into one `StubParameters` of the language it names, and a parameter of another language contradicts it (`Foreign`), as for Rust. The typed parsers (`RustStubParameters`, `JavaStubParameters`, `TsStubParameters`, `PythonStubParameters`) parse only their own language: another language's invocation is refused with `WrongLanguage`.

The defaults follow decision 10 of ADR 0081: where no sane default exists the parameter is required.

- **`java_package`**, the package of the stubs: the parameter when given; else the `java_package` option of the contract's first `.proto` file (by name); else **required**, and the refusal names that file. Where the stubs go is a choice a build makes, and a protobuf package such as `acme.orders.v1` is rarely the Java package its owner wants.
- **`ts_import_extension`** is `.js` unless it is `none`: Node's ES modules and `tsc`'s `nodenext` resolution, which the TypeScript SDK targets (Node 22), need the extension; a bundler user says `none`. Any other value is refused.
- **`python_package`**, an optional root prefix, is put before the module path of each message module (`<path of the file>_pb2`, `-` becoming `_`) and before the stub's path; the modules follow the paths of the proto files, which is what `protoc` and `buf` produce, and a project that generates under another root names it.

A value is checked where it is read: a Java package is dotted Java identifiers none of which is a keyword, a Python package the same for Python, so a bad value is a refusal naming it and not a stub that does not compile.

## Consequences

A Java invocation of a proto file that sets no `java_package` fails until the project names the package, which is one `opt` in a `buf.gen.yaml`. The three emitters share one dispatch in the plugin and one set of refusals. An invocation can no longer ask the Rust parser for Java and get "unsupported": it gets the language it gave.
