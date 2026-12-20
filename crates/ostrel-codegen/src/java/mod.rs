//! The Java emitter: the stubs a `lang=java` invocation answers with.
//!
//! The messages are protobuf-java's, which the user generates alongside, so every message is named by
//! the fully qualified class `protoc` gives it and no import can collide with a name of the contract. What
//! the stub holds is declarative: each op is one `Op` the runtime calls and serves, and the typed methods
//! of the client and the handler are thin around it. A stub checks the runtime it was generated for when a
//! client or its handlers are built, which is where a Java program first binds to the runtime.

mod names;

use crate::base64;
use crate::contract::{
    Contract, KeyField, KeyFieldLeaf, MessageType, Op, ScalarKind, Service, Shape,
};
use crate::generated::{GeneratedFile, REQUIRED_RUNTIME};
use crate::keywords::{JAVA, JAVA_OBJECT_MEMBERS};
use crate::naming::{NameError, Scope, check_variants};
use crate::parameters::{JavaStubParameters, Language};
use crate::source::Source;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum JavaStubError {
    #[error(
        "the file `{file}` sets no `java_package` option, so the parameter `java_package` is required"
    )]
    PackageRequired { file: String },
    #[error(transparent)]
    Name(#[from] NameError),
}

/// The package of the runtime every stub imports from.
const SDK_PACKAGE: &str = "io.github.naharoo.ostrel.sdk";

/// The types of the runtime a stub may import, which no class the stub declares may be named like.
const SDK_TYPES: [&str; 20] = [
    "Attachment",
    "BidiStream",
    "Branches",
    "CallException",
    "CallHandle",
    "CallId",
    "CallOptions",
    "ClientStream",
    "Collected",
    "Ctx",
    "DeclaredReply",
    "HandlerEntry",
    "HandlerException",
    "Handlers",
    "Incoming",
    "Op",
    "Ostrel",
    "Runtime",
    "Sender",
    "ServerStream",
];

/// The members of a service class every stub declares.
const SERVICE_MEMBERS: [&str; 3] = ["Client", "Handler", "Ops"];

/// The method of a handler that turns an implementor into the handlers a responder serves.
const HANDLERS_METHOD: &str = "handlers";

/// How many characters of base64 one string literal of the descriptor set holds.
const CHARACTERS_PER_LITERAL: usize = 96;

/// The stubs of `contract`: a class per service and the class that carries its canonical descriptor set.
pub fn generate(
    contract: &Contract,
    parameters: &JavaStubParameters,
) -> Result<Vec<GeneratedFile>, JavaStubError> {
    let package = stub_package(contract, parameters)?;
    check_names(contract, &package)?;
    let mut files: Vec<GeneratedFile> = contract
        .services()
        .iter()
        .map(|service| {
            Ok(GeneratedFile::new(
                file_name(&package, &names::type_name(service.name())),
                service_source(contract, &package, service)?,
            ))
        })
        .collect::<Result<_, NameError>>()?;
    files.push(GeneratedFile::new(
        file_name(&package, &names::descriptor_class_name(contract)),
        descriptor_source(contract, &package),
    ));
    Ok(files)
}

/// The package the stubs are in: the parameter, else the option of the contract's first file.
fn stub_package(
    contract: &Contract,
    parameters: &JavaStubParameters,
) -> Result<String, JavaStubError> {
    if let Some(package) = parameters.package() {
        return Ok(package.as_str().to_owned());
    }
    let first = contract.sources().first();
    first
        .and_then(|source| source.java_package())
        .map(str::to_owned)
        .ok_or_else(|| JavaStubError::PackageRequired {
            file: first.map_or_else(String::new, |source| source.name().to_owned()),
        })
}

fn file_name(package: &str, class: &str) -> String {
    format!("{}/{class}.java", package.replace('.', "/"))
}

fn qualified(contract: &Contract, service: &Service) -> String {
    format!("{}.{}", contract.package(), service.name())
}

/// Refuses a contract whose names Java cannot keep apart, before a line is written.
fn check_names(contract: &Contract, package: &str) -> Result<(), JavaStubError> {
    let mut classes = Scope::new(Language::Java, JAVA, &SDK_TYPES);
    let mut stub_classes: Vec<(String, String)> = Vec::new();
    for service in contract.services() {
        let name = names::type_name(service.name());
        let element = qualified(contract, service);
        classes.claim(name.clone(), &element)?;
        stub_classes.push((name, element));
    }
    let descriptor = names::descriptor_class_name(contract);
    classes.claim(descriptor.clone(), contract.package().as_str())?;
    stub_classes.push((descriptor, contract.package().as_str().to_owned()));
    for (message_package, class) in names::top_level_classes(contract) {
        if message_package != package {
            continue;
        }
        if let Some((name, element)) = stub_classes.iter().find(|(name, _)| *name == class) {
            return Err(NameError::Clash {
                language: Language::Java,
                name: name.clone(),
                first: format!("{message_package}.{class}"),
                second: element.clone(),
            }
            .into());
        }
    }
    for service in contract.services() {
        check_service(contract, service)?;
    }
    Ok(())
}

fn check_service(contract: &Contract, service: &Service) -> Result<(), NameError> {
    let mut client = Scope::new(Language::Java, JAVA, JAVA_OBJECT_MEMBERS);
    for op in service.ops() {
        for name in client_methods(op) {
            client.claim(name, &op.id().to_string())?;
        }
    }
    let mut handler = Scope::new(Language::Java, JAVA, &[HANDLERS_METHOD]);
    for op in service.ops() {
        handler.claim(names::method_name(op.method()), &op.id().to_string())?;
    }
    let own_class = names::type_name(service.name());
    if SERVICE_MEMBERS.contains(&own_class.as_str()) {
        return Err(NameError::Reserved {
            language: Language::Java,
            name: own_class,
            element: qualified(contract, service),
        });
    }
    let mut types = Scope::new(Language::Java, JAVA, &SDK_TYPES);
    types.claim(own_class, &qualified(contract, service))?;
    for member in SERVICE_MEMBERS {
        types.claim(member, &qualified(contract, service))?;
    }
    let mut constants = Scope::new(Language::Java, &[], &[]);
    for op in service.ops() {
        let element = op.id().to_string();
        types.claim(error_of(op), &element)?;
        constants.claim(names::constant_name(op.method()), &element)?;
        check_variants(op.id(), op.declared_errors(), variant_of)?;
        let mut variants = Scope::new(Language::Java, JAVA, &RECORD_RESERVED);
        variants.claim(error_of(op), &element)?;
        for declared in op.declared_errors() {
            variants.claim(variant_of(declared), declared.full_name())?;
        }
    }
    Ok(())
}

/// What a record of a declared error must not be named like: the types the interface around it uses.
const RECORD_RESERVED: [&str; 24] = [
    "Attachment",
    "BidiStream",
    "Branches",
    "CallException",
    "CallHandle",
    "CallId",
    "CallOptions",
    "ClientStream",
    "Collected",
    "Ctx",
    "DeclaredReply",
    "Deprecated",
    "HandlerEntry",
    "HandlerException",
    "Handlers",
    "Incoming",
    "Object",
    "Op",
    "Ostrel",
    "Override",
    "Runtime",
    "Sender",
    "ServerStream",
    "String",
];

fn error_of(op: &Op) -> String {
    format!("{}Error", names::type_name(op.method()))
}

fn variant_of(declared: &MessageType) -> String {
    names::type_name(declared.nesting().last().map_or("", String::as_str))
}

/// The names of the client methods an op generates, in the order they are declared.
fn client_methods(op: &Op) -> Vec<String> {
    let method = names::method_name(op.method());
    let camel = names::type_name(op.method());
    match shape_of(op) {
        Shape::Unary => vec![
            method.clone(),
            format!("{method}Async"),
            format!("start{camel}"),
            format!("attach{camel}"),
        ],
        Shape::Broadcast => vec![format!("{method}Branches"), format!("{method}Collect")],
        Shape::RequestStream | Shape::StreamRequest | Shape::Channel => vec![method],
    }
}

fn shape_of(op: &Op) -> Shape {
    op.shape()
}

fn header(contract: &Contract) -> [String; 2] {
    [
        format!(
            "// Generated by protoc-gen-ostrel from the contract `{}`. Do not edit.",
            contract.package()
        ),
        String::new(),
    ]
}

fn service_source(
    contract: &Contract,
    package: &str,
    service: &Service,
) -> Result<String, NameError> {
    let mut body = Source::new("    ");
    let class = names::type_name(service.name());
    let descriptor = names::descriptor_class_name(contract);
    body.line(format!(
        "/** The service `{}`: its op ids, a client and the handler a responder implements. */",
        qualified(contract, service)
    ));
    body.block(&format!("public final class {class} {{"), "}", |body| {
        for op in service.ops() {
            body.line(format!(
                "public static final String {} = \"{}\";",
                names::constant_name(op.method()),
                op.id()
            ));
        }
        body.blank();
        body.line(format!("private {class}() {{}}"));
        body.blank();
        client(contract, service, &descriptor, body);
        body.blank();
        handler(contract, service, &descriptor, body);
        for op in service.ops() {
            body.blank();
            declared_error(contract, op, body);
        }
        body.blank();
        ops(contract, service, &class, &descriptor, body);
    });
    let body = body.finish();
    check_packages_are_not_hidden(contract, service, package, &body)?;
    let mut source = Source::new("    ");
    for line in header(contract) {
        source.line(line);
    }
    source.line(format!("package {package};"));
    source.blank();
    for sdk in imports_used_by(&body) {
        source.line(format!("import {SDK_PACKAGE}.{sdk};"));
    }
    source.blank();
    let mut text = source.finish();
    text.push_str(&body);
    Ok(text)
}

/// The classes of `java.lang`, which every compilation unit has in scope.
const JAVA_LANG_TYPES: [&str; 14] = [
    "Boolean",
    "Byte",
    "Character",
    "Double",
    "Exception",
    "Float",
    "Integer",
    "Long",
    "Math",
    "Object",
    "Override",
    "Short",
    "String",
    "System",
];

/// The parameters of the stub's methods whose bodies name a message class in an expression
/// (`X.parseFrom(payload)` in an error interface's `decode`).
const PARAMETERS_BESIDE_MESSAGE_EXPRESSIONS: [&str; 2] = ["typeName", "payload"];

/// Refuses a message whose package starts with a name that stands for something else where the stub writes
/// the message's class. A type in scope hides a package wherever the name is ambiguous, in a signature as in
/// an expression; a variable (a constant, a parameter) only in an expression. In scope in a service's file
/// are the types and constants it declares, the parameters of its `decode`, every top-level class of the stub
/// package (the contract's other services, the descriptor class, the classes `protoc` writes there), the
/// runtime types it imports, and `java.lang`. `java.lang` is listed in part: a package starting with one of
/// its other classes does not compile in `protoc-java`'s own output either, so the message never reaches a stub.
fn check_packages_are_not_hidden(
    contract: &Contract,
    service: &Service,
    package: &str,
    body: &str,
) -> Result<(), NameError> {
    let code = code_of(body);
    let mut obscuring: Vec<String> = PARAMETERS_BESIDE_MESSAGE_EXPRESSIONS
        .iter()
        .chain(&JAVA_LANG_TYPES)
        .map(|name| (*name).to_owned())
        .collect();
    obscuring.extend(imports_used_by(body).into_iter().map(str::to_owned));
    obscuring.extend(types_declared_by(&code));
    obscuring.extend(
        contract
            .services()
            .iter()
            .map(|other| names::type_name(other.name())),
    );
    obscuring.push(names::descriptor_class_name(contract));
    obscuring.extend(
        names::top_level_classes(contract)
            .into_iter()
            .filter(|(message_package, _)| message_package == package)
            .map(|(_, class)| class),
    );
    obscuring.extend(
        service
            .ops()
            .iter()
            .map(|op| names::constant_name(op.method())),
    );
    for op in service.ops() {
        for message in [op.request_type(), op.response_type()]
            .into_iter()
            .chain(op.declared_errors())
        {
            let class = class_of(contract, message);
            let first = class.split('.').next().unwrap_or_default();
            if obscuring.iter().any(|name| name == first) {
                return Err(NameError::Obscured {
                    language: Language::Java,
                    name: first.to_owned(),
                    element: message.full_name().to_owned(),
                });
            }
        }
    }
    Ok(())
}

/// The names of the classes, interfaces, records and enums a body declares.
fn types_declared_by(code: &str) -> Vec<String> {
    let words: Vec<&str> = code
        .split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .filter(|word| !word.is_empty())
        .collect();
    words
        .iter()
        .zip(words.iter().skip(1))
        .filter(|(keyword, _)| matches!(**keyword, "class" | "interface" | "record" | "enum"))
        .map(|(_, name)| (*name).to_owned())
        .collect()
}

/// The lines of a body without its string literals and its comments, which hold no name of the code.
fn code_of(body: &str) -> String {
    let mut code = String::new();
    for line in body.lines() {
        let mut characters = line.chars().peekable();
        let mut in_string = false;
        while let Some(character) = characters.next() {
            match (in_string, character) {
                (true, '"') => in_string = false,
                (true, _) => {}
                (false, '"') => in_string = true,
                (false, '/') if characters.peek() == Some(&'/') => break,
                (false, '/') if characters.peek() == Some(&'*') => {
                    let mut previous = ' ';
                    for inner in characters.by_ref() {
                        if previous == '*' && inner == '/' {
                            break;
                        }
                        previous = inner;
                    }
                }
                (false, _) => code.push(character),
            }
        }
        code.push('\n');
    }
    code
}

/// The runtime types a body names, in alphabetical order.
fn imports_used_by(body: &str) -> Vec<&'static str> {
    let words: Vec<&str> = body
        .split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .collect();
    SDK_TYPES
        .into_iter()
        .filter(|name| words.contains(name))
        .collect()
}

fn class_of(contract: &Contract, message: &MessageType) -> String {
    names::message_class(contract, message)
}

fn client(contract: &Contract, service: &Service, descriptor: &str, body: &mut Source) {
    body.line("/** A caller's client of the service. */");
    body.block("public static final class Client {", "}", |body| {
        body.line("private final Ostrel ostrel;");
        body.blank();
        body.block("public Client(Ostrel ostrel) {", "}", |body| {
            body.line(format!("{descriptor}.requireRuntime();"));
            body.line("this.ostrel = java.util.Objects.requireNonNull(ostrel, \"ostrel\");");
        });
        for op in service.ops() {
            client_op(contract, op, body);
        }
    });
}

fn deprecated(op: &Op, body: &mut Source) {
    if op.is_deprecated() {
        body.line("@Deprecated");
    }
}

fn method(body: &mut Source, op: &Op, signature: &str, statement: &str) {
    body.blank();
    deprecated(op, body);
    body.block(&format!("{signature} {{"), "}", |body| {
        body.line(statement);
    });
}

fn client_op(contract: &Contract, op: &Op, body: &mut Source) {
    let request = class_of(contract, op.request_type());
    let response = class_of(contract, op.response_type());
    let name = names::method_name(op.method());
    let call = format!("Ops.{}", names::constant_name(op.method()));
    match op.shape() {
        Shape::Unary => unary_methods(
            op,
            &names::type_name(op.method()),
            &request,
            &response,
            body,
        ),
        Shape::Broadcast => {
            for (result, label, delegate) in [
                (
                    format!("Branches<{response}>"),
                    format!("{name}Branches"),
                    "branches",
                ),
                (
                    format!("Collected<{response}>"),
                    format!("{name}Collect"),
                    "collect",
                ),
            ] {
                with_default_options(body, op, &result, &label, &request, delegate, &call);
            }
        }
        Shape::RequestStream => {
            let result = format!("ServerStream<{response}>");
            with_default_options(body, op, &result, &name, &request, "requestStream", &call);
        }
        Shape::StreamRequest | Shape::Channel => {
            let (result, delegate) = if op.shape() == Shape::StreamRequest {
                (
                    format!("ClientStream<{request}, {response}>"),
                    "streamRequest",
                )
            } else {
                (format!("BidiStream<{request}, {response}>"), "channel")
            };
            method(
                body,
                op,
                &format!("public {result} {name}()"),
                &format!("return {name}(CallOptions.none());"),
            );
            method(
                body,
                op,
                &format!("public {result} {name}(CallOptions options)"),
                &format!("return ostrel.{delegate}({call}, options);"),
            );
            method(
                body,
                op,
                &format!("public {result} {name}(CallOptions options, {request} first)"),
                &format!(
                    "return ostrel.{delegate}({call}, options, java.util.Objects.requireNonNull(first, \"first\"));"
                ),
            );
        }
    }
}

/// The blocking, asynchronous and started calls of a unary op, and the attach to one that is running.
fn unary_methods(op: &Op, camel: &str, request: &str, response: &str, body: &mut Source) {
    let name = names::method_name(op.method());
    let call = format!("Ops.{}", names::constant_name(op.method()));
    let future = format!("java.util.concurrent.CompletableFuture<{response}>");
    let handle = format!("CallHandle<{response}>");
    for (result, label, delegate) in [
        (response, name.clone(), "call"),
        (future.as_str(), format!("{name}Async"), "callAsync"),
        (handle.as_str(), format!("start{camel}"), "start"),
    ] {
        with_default_options(body, op, result, &label, request, delegate, &call);
    }
    method(
        body,
        op,
        &format!("public Attachment<{response}> attach{camel}(CallId callId)"),
        &format!("return ostrel.attach({call}, callId);"),
    );
}

/// A method that takes the options of the call, and the one that gives it none.
fn with_default_options(
    body: &mut Source,
    op: &Op,
    result: &str,
    label: &str,
    request: &str,
    delegate: &str,
    call: &str,
) {
    method(
        body,
        op,
        &format!("public {result} {label}({request} request)"),
        &format!("return {label}(request, CallOptions.none());"),
    );
    method(
        body,
        op,
        &format!("public {result} {label}({request} request, CallOptions options)"),
        &format!("return ostrel.{delegate}({call}, request, options);"),
    );
}

fn handler(contract: &Contract, service: &Service, descriptor: &str, body: &mut Source) {
    body.line("/** What a responder implements to serve the service: one method per op. */");
    body.block("public interface Handler {", "}", |body| {
        for op in service.ops() {
            let request = class_of(contract, op.request_type());
            let response = class_of(contract, op.response_type());
            let name = names::method_name(op.method());
            let signature = match shape_of(op) {
                Shape::Unary | Shape::Broadcast => {
                    format!("{response} {name}(Ctx ctx, {request} request)")
                }
                Shape::RequestStream => {
                    format!("void {name}(Ctx ctx, {request} request, Sender<{response}> out)")
                }
                Shape::StreamRequest => {
                    format!("{response} {name}(Ctx ctx, Incoming<{request}> items)")
                }
                Shape::Channel => format!(
                    "void {name}(Ctx ctx, Incoming<{request}> items, Sender<{response}> out)"
                ),
            };
            body.line(format!("{signature} throws HandlerException;"));
            body.blank();
        }
        body.block(
            &format!("default Handlers {HANDLERS_METHOD}() {{"),
            "}",
            |body| {
                body.line(format!("{descriptor}.requireRuntime();"));
                body.line("return Handlers.forContract(");
                body.indent();
                body.indent();
                body.line(format!("{descriptor}.CONTENT_HASH,"));
                body.line(format!("{descriptor}.descriptorSet(),"));
                let entries: Vec<String> = service
                    .ops()
                    .iter()
                    .map(|op| {
                        let entry = match shape_of(op) {
                            Shape::Unary | Shape::Broadcast => "unary",
                            Shape::RequestStream => "requestStream",
                            Shape::StreamRequest => "streamRequest",
                            Shape::Channel => "channel",
                        };
                        format!(
                            "HandlerEntry.{entry}(Ops.{}, this::{})",
                            names::constant_name(op.method()),
                            names::method_name(op.method())
                        )
                    })
                    .collect();
                let last = entries.len().saturating_sub(1);
                for (position, entry) in entries.iter().enumerate() {
                    body.line(format!(
                        "{entry}{}",
                        if position == last { ");" } else { "," }
                    ));
                }
                body.dedent();
                body.dedent();
            },
        );
    });
}

fn declared_error(contract: &Contract, op: &Op, body: &mut Source) {
    let interface = error_of(op);
    let declared = op.declared_errors();
    body.line(format!("/** The errors `{}` declares. */", op.id()));
    let head = if declared.is_empty() {
        format!("public interface {interface} extends DeclaredReply {{")
    } else {
        format!("public sealed interface {interface} extends DeclaredReply {{")
    };
    body.block(&head, "}", |body| {
        for error in declared {
            let class = class_of(contract, error);
            body.line(format!(
                "record {}({class} error) implements {interface} {{",
                variant_of(error)
            ));
            body.indent();
            body.line("@Override");
            body.block("public String typeName() {", "}", |body| {
                body.line(format!("return \"{}\";", error.full_name()));
            });
            body.blank();
            body.line("@Override");
            body.block("public byte[] payload() {", "}", |body| {
                body.line("return error.toByteArray();");
            });
            body.dedent();
            body.line("}");
            body.blank();
        }
        body.block(
            &format!("static java.util.Optional<{interface}> of(CallException exception) {{"),
            "}",
            |body| {
                body.line(format!("return exception.declared({interface}::decode);"));
            },
        );
        body.blank();
        if declared.is_empty() {
            body.block(
                &format!(
                    "static java.util.Optional<{interface}> decode(String typeName, byte[] payload) {{"
                ),
                "}",
                |body| {
                    body.line("return java.util.Optional.empty();");
                },
            );
        } else {
            body.line(format!(
                "static java.util.Optional<{interface}> decode(String typeName, byte[] payload)"
            ));
            body.indent();
            body.indent();
            body.line("throws com.google.protobuf.InvalidProtocolBufferException {");
            body.dedent();
            body.line("return switch (typeName) {");
            body.indent();
            for error in declared {
                let class = class_of(contract, error);
                body.line(format!("case \"{}\" ->", error.full_name()));
                body.indent();
                body.indent();
                body.line(format!(
                    "java.util.Optional.of(new {}({class}.parseFrom(payload)));",
                    variant_of(error)
                ));
                body.dedent();
                body.dedent();
            }
            body.line("default -> java.util.Optional.empty();");
            body.dedent();
            body.line("};");
            body.dedent();
            body.line("}");
        }
    });
}

fn ops(contract: &Contract, service: &Service, class: &str, descriptor: &str, body: &mut Source) {
    body.block("private static final class Ops {", "}", |body| {
        body.line("private Ops() {}");
        for op in service.ops() {
            body.blank();
            op_declaration(contract, op, class, descriptor, body);
        }
    });
}

fn op_declaration(contract: &Contract, op: &Op, class: &str, descriptor: &str, body: &mut Source) {
    let request = class_of(contract, op.request_type());
    let response = class_of(contract, op.response_type());
    let factory = match shape_of(op) {
        Shape::Unary => "unary",
        Shape::Broadcast => "broadcast",
        Shape::RequestStream => "requestStream",
        Shape::StreamRequest => "streamRequest",
        Shape::Channel => "channel",
    };
    let constant = names::constant_name(op.method());
    body.line(format!(
        "static final Op<{request}, {response}, {}> {constant} =",
        error_of(op)
    ));
    body.indent();
    body.indent();
    body.line(format!("Op.{factory}("));
    body.indent();
    body.indent();
    body.line(format!("{class}.{constant},"));
    body.line(format!("{descriptor}.CONTENT_HASH,"));
    body.line(format!("\"{}\",", op.request_type().full_name()));
    body.line(format!("{request}.parser(),"));
    body.line(format!("{response}.parser(),"));
    let modifiers = modifiers_of(op);
    let decoder = format!("{}::decode", error_of(op));
    if modifiers.is_empty() {
        body.line(format!("{decoder});"));
    } else {
        body.line(format!("{decoder})"));
    }
    body.dedent();
    body.dedent();
    body.indent();
    let last = modifiers.len().saturating_sub(1);
    for (position, modifier) in modifiers.iter().enumerate() {
        body.line(format!(
            "{modifier}{}",
            if position == last { ";" } else { "" }
        ));
    }
    body.dedent();
    body.dedent();
    body.dedent();
}

/// What an op says of itself beyond its types: the delivery, the key, the group and the deprecation.
fn modifiers_of(op: &Op) -> Vec<String> {
    let mut modifiers = Vec::new();
    if op.delivers_at_least_once() {
        modifiers.push(".atLeastOnce()".to_owned());
        if op.requires_a_generated_key_in_header() {
            modifiers.push(".generatingMissingKey()".to_owned());
        } else if op.key_field().is_some() {
            modifiers.push(".keyedByRequest()".to_owned());
        }
    } else if op.takes_key_from_header() {
        modifiers.push(".keyedByHeader()".to_owned());
    }
    if let Some((key, empty)) = op
        .key_field()
        .and_then(|key| empty_key(key).map(|empty| (key, empty)))
    {
        modifiers.push(format!(".keyField(\"{}\", request -> {empty})", key.path()));
    }
    if op.caller_targets_group() {
        modifiers.push(".targetsGroup()".to_owned());
    }
    if op.is_deprecated() {
        modifiers.push(".deprecated()".to_owned());
    }
    modifiers
}

/// The condition that holds when the key field is absent or empty, or nothing for a key no request can
/// leave empty.
fn empty_key(key: &KeyField) -> Option<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut holder = "request".to_owned();
    for (message, place) in key.messages().iter().zip(key.places()) {
        let accessor = names::accessor_name(message, place);
        terms.push(format!("!{holder}.has{accessor}()"));
        holder = format!("{holder}.get{accessor}()");
    }
    if let Some(term) = empty_leaf(&holder, key.leaf()) {
        terms.push(term);
    }
    (!terms.is_empty()).then(|| terms.join(" || "))
}

fn empty_leaf(holder: &str, leaf: &KeyFieldLeaf) -> Option<String> {
    let accessor = names::accessor_name(leaf.name(), leaf.place());
    match (leaf.kind(), leaf.has_explicit_presence()) {
        (ScalarKind::Text | ScalarKind::Bytes, _) => {
            Some(format!("{holder}.get{accessor}().isEmpty()"))
        }
        (ScalarKind::Integer, false) => None,
        (ScalarKind::Integer, true) => Some(format!("!{holder}.has{accessor}()")),
    }
}

fn descriptor_source(contract: &Contract, package: &str) -> String {
    let class = names::descriptor_class_name(contract);
    let mut body = Source::new("    ");
    body.line(format!(
        "/** The canonical descriptor set of the contract `{}` and the runtime it needs. */",
        contract.package()
    ));
    body.block(&format!("public final class {class} {{"), "}", |body| {
        body.line("/** The content hash of the descriptor set, which a responder registers this contract by. */");
        body.line(format!(
            "public static final String CONTENT_HASH = \"{}\";",
            contract.descriptor_set().content_hash()
        ));
        body.blank();
        body.line("/** The versions of the runtime that read the gateway protocol the way this stub expects. */");
        body.line(format!(
            "public static final String REQUIRED_RUNTIME = \"{REQUIRED_RUNTIME}\";"
        ));
        body.blank();
        body.block("private static final String[] DESCRIPTOR_SET = {", "};", |body| {
            let encoded = base64::encode(contract.descriptor_set().as_bytes());
            for chunk in encoded.as_bytes().chunks(CHARACTERS_PER_LITERAL) {
                body.line(format!("\"{}\",", String::from_utf8_lossy(chunk)));
            }
        });
        body.blank();
        body.line(format!("private {class}() {{}}"));
        body.blank();
        body.line("/** Refuses a runtime outside `REQUIRED_RUNTIME`. */");
        body.block("static void requireRuntime() {", "}", |body| {
            body.line("Runtime.require(REQUIRED_RUNTIME);");
        });
        body.blank();
        body.line("/** The bytes of the canonical descriptor set. */");
        body.block("public static byte[] descriptorSet() {", "}", |body| {
            body.line("return java.util.Base64.getDecoder().decode(String.join(\"\", DESCRIPTOR_SET));");
        });
    });
    let body = body.finish();
    let mut source = Source::new("    ");
    for line in header(contract) {
        source.line(line);
    }
    source.line(format!("// {}", contract.descriptor_set().content_hash()));
    source.blank();
    source.line(format!("package {package};"));
    source.blank();
    source.line(format!("import {SDK_PACKAGE}.Runtime;"));
    source.blank();
    let mut text = source.finish();
    text.push_str(&body);
    text
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
