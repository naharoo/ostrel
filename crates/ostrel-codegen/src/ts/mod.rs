//! The TypeScript emitter: the module a `lang=ts` invocation answers with.
//!
//! The messages are `@bufbuild/protobuf` v2's, which the user generates alongside, so a stub imports
//! each message module by namespace (`pb0`, `pb1`, …) and no import can collide with a name of the
//! contract. What the stub holds is declarative, as in Java: each op is one value the runtime calls and
//! serves, and the typed methods of the client and the handler functions only pick the runtime's entry
//! point of the op's shape. The stub checks the runtime it was generated for when it is imported, and
//! at `tsc` time through a brand the runtime defines.

mod names;

use crate::base64;
use crate::contract::{
    Contract, KeyField, KeyFieldLeaf, MessageType, Op, ScalarKind, Service, Shape,
};
use crate::generated::{GeneratedFile, REQUIRED_RUNTIME};
use crate::keywords::{TYPESCRIPT_KEYWORDS, TYPESCRIPT_MEMBERS};
use crate::naming::{NameError, Scope, check_variants};
use crate::parameters::{Language, TsImportExtension, TsStubParameters};
use crate::source::Source;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TsStubError {
    #[error(transparent)]
    Name(#[from] NameError),
}

/// What a module of a stub declares besides what it generates per service, and the globals the generated
/// code names unqualified, which a declaration of the same name would shadow.
const RESERVED_ITEMS: [&str; 12] = [
    "CONTENT_HASH",
    "DESCRIPTOR_SET",
    "Error",
    "Object",
    "Promise",
    "REQUIRED_RUNTIME",
    "RUNTIME_ADMITTED",
    "Readonly",
    "Record",
    "Symbol",
    "Uint8Array",
    "Array",
];

/// How many characters of base64 one string literal of the descriptor set holds.
const CHARACTERS_PER_LITERAL: usize = 96;

/// The most terms of an emptiness test that stay on the line of `isEmpty`.
const TERMS_ON_ONE_LINE: usize = 2;

/// The module of `contract`, beside its first file.
pub fn generate(
    contract: &Contract,
    parameters: &TsStubParameters,
) -> Result<Vec<GeneratedFile>, TsStubError> {
    check_names(contract)?;
    let first = contract
        .sources()
        .first()
        .map_or_else(String::new, |source| source.name().to_owned());
    Ok(vec![GeneratedFile::new(
        names::stub_path(&first),
        module_source(contract, parameters, &first),
    )])
}

fn qualified(contract: &Contract, service: &Service) -> String {
    format!("{}.{}", contract.package(), service.name())
}

fn error_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Error",
        names::type_name(service.name()),
        names::type_name(op.method())
    )
}

fn errors_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Errors",
        names::method_name(service.name()),
        names::type_name(op.method())
    )
}

fn op_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Op",
        names::method_name(service.name()),
        names::type_name(op.method())
    )
}

fn client_of(service: &Service) -> String {
    format!("{}Client", names::type_name(service.name()))
}

fn handler_of(service: &Service) -> String {
    format!("{}Handler", names::type_name(service.name()))
}

fn handlers_of(service: &Service) -> String {
    format!("{}Handlers", names::method_name(service.name()))
}

/// The tag of a declared error in its union: the name of its message.
fn variant_of(declared: &MessageType) -> String {
    declared.nesting().last().cloned().unwrap_or_default()
}

/// The methods of a client an op generates, in the order they are declared.
fn client_methods(op: &Op) -> Vec<String> {
    let method = names::method_name(op.method());
    let camel = names::type_name(op.method());
    match op.shape() {
        Shape::Unary => vec![method, format!("start{camel}"), format!("attach{camel}")],
        Shape::Broadcast => vec![format!("{method}Branches"), format!("{method}Collect")],
        Shape::RequestStream | Shape::StreamRequest | Shape::Channel => vec![method],
    }
}

/// Refuses a contract whose names TypeScript cannot keep apart, before a line is written.
fn check_names(contract: &Contract) -> Result<(), NameError> {
    let mut module = Scope::new(Language::TypeScript, &[], &RESERVED_ITEMS);
    for service in contract.services() {
        let element = qualified(contract, service);
        for name in [
            names::type_name(service.name()),
            client_of(service),
            handler_of(service),
            handlers_of(service),
        ] {
            module.claim(name, &element)?;
        }
        let mut client = Scope::new(
            Language::TypeScript,
            TYPESCRIPT_KEYWORDS,
            TYPESCRIPT_MEMBERS,
        );
        let mut handler = Scope::new(
            Language::TypeScript,
            TYPESCRIPT_KEYWORDS,
            TYPESCRIPT_MEMBERS,
        );
        for op in service.ops() {
            let element = op.id().to_string();
            for name in client_methods(op) {
                client.claim(name, &element)?;
            }
            handler.claim(names::method_name(op.method()), &element)?;
            for name in [
                error_of(service, op),
                errors_of(service, op),
                op_of(service, op),
            ] {
                module.claim(name, &element)?;
            }
            check_variants(op.id(), op.declared_errors(), variant_of)?;
        }
    }
    Ok(())
}

/// The message modules the stub imports: the files that declare a message an op or a declared error
/// names, by name, each with the alias its types are reached through.
fn message_files(contract: &Contract) -> Vec<String> {
    let mut files: Vec<String> = contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .flat_map(|op| {
            [op.request_type(), op.response_type()]
                .into_iter()
                .chain(op.declared_errors())
        })
        .map(|message| message.file().to_owned())
        .collect();
    files.sort();
    files.dedup();
    files
}

/// The type of a message as protobuf-es writes it, reached through the alias of its file.
struct Messages {
    files: Vec<String>,
}

impl Messages {
    fn alias(&self, message: &MessageType) -> String {
        let position = self
            .files
            .iter()
            .position(|file| file == message.file())
            .unwrap_or_default();
        format!("pb{position}")
    }

    fn type_of(&self, message: &MessageType) -> String {
        format!(
            "{}.{}",
            self.alias(message),
            names::message_type(message.nesting())
        )
    }

    fn schema_of(&self, message: &MessageType) -> String {
        format!("{}Schema", self.type_of(message))
    }
}

fn module_source(contract: &Contract, parameters: &TsStubParameters, first: &str) -> String {
    let messages = Messages {
        files: message_files(contract),
    };
    let mut source = Source::new("  ");
    source.line(format!(
        "// Generated by protoc-gen-ostrel from the contract `{}`. Do not edit.",
        contract.package()
    ));
    source.blank();
    imports(contract, parameters, &messages, first, &mut source);
    source.blank();
    runtime_requirement(contract, &mut source);
    for service in contract.services() {
        source.blank();
        op_ids(service, &mut source);
        for op in service.ops() {
            source.blank();
            declared_errors(service, op, &messages, &mut source);
        }
        for op in service.ops() {
            source.blank();
            op_declaration(service, op, &messages, &mut source);
        }
        source.blank();
        client(service, &messages, &mut source);
        source.blank();
        handler(service, &messages, &mut source);
    }
    source.finish()
}

fn imports(
    contract: &Contract,
    parameters: &TsStubParameters,
    messages: &Messages,
    first: &str,
    source: &mut Source,
) {
    if contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .any(|op| !op.declared_errors().is_empty())
    {
        source.line("import * as protobuf from \"@bufbuild/protobuf\";");
    }
    source.line("import * as sdk from \"@naharoo/ostrel-sdk\";");
    let directory = names::directory_of(first);
    for (position, file) in messages.files.iter().enumerate() {
        let module = names::relative_import(directory, &names::message_module(file));
        source.line(format!(
            "import * as pb{position} from \"{module}{}\";",
            match parameters.import_extension() {
                TsImportExtension::Js => ".js",
                TsImportExtension::None => "",
            }
        ));
    }
}

fn runtime_requirement(contract: &Contract, source: &mut Source) {
    source.line(format!(
        "export const CONTENT_HASH = \"{}\";",
        contract.descriptor_set().content_hash()
    ));
    source.line(format!(
        "export const REQUIRED_RUNTIME = \"{REQUIRED_RUNTIME}\";"
    ));
    source.blank();
    source.line("sdk.requireRuntime(REQUIRED_RUNTIME);");
    source
        .line("export const RUNTIME_ADMITTED: sdk.RuntimeAdmits<typeof REQUIRED_RUNTIME> = true;");
    source.blank();
    source.line("export const DESCRIPTOR_SET: Uint8Array = sdk.bytesFromBase64(");
    source.indent();
    source.line("[");
    source.indent();
    let encoded = base64::encode(contract.descriptor_set().as_bytes());
    for chunk in encoded.as_bytes().chunks(CHARACTERS_PER_LITERAL) {
        source.line(format!("\"{}\",", String::from_utf8_lossy(chunk)));
    }
    source.dedent();
    source.line("].join(\"\"),");
    source.dedent();
    source.line(");");
}

fn op_ids(service: &Service, source: &mut Source) {
    source.block(
        &format!("export const {} = {{", names::type_name(service.name())),
        "} as const;",
        |source| {
            for op in service.ops() {
                source.line(format!(
                    "{}: \"{}\",",
                    names::constant_name(op.method()),
                    op.id()
                ));
            }
        },
    );
}

fn declared_errors(service: &Service, op: &Op, messages: &Messages, source: &mut Source) {
    let union = error_of(service, op);
    let codec = errors_of(service, op);
    let declared = op.declared_errors();
    if declared.is_empty() {
        source.line(format!("export type {union} = never;"));
    } else {
        source.line(format!("export type {union} ="));
        let last = declared.len() - 1;
        for (position, error) in declared.iter().enumerate() {
            source.line(format!(
                "  | {{ readonly type: \"{}\"; readonly error: {} }}{}",
                variant_of(error),
                messages.type_of(error),
                if position == last { ";" } else { "" }
            ));
        }
    }
    source.blank();
    source.block(
        &format!("const {codec}: sdk.DeclaredErrors<{union}> = {{"),
        "};",
        |source| {
            if declared.is_empty() {
                source.block("decode() {", "},", |source| {
                    source.line("return undefined;");
                });
                source.block("encode(error) {", "},", |source| {
                    source.line("return error;");
                });
                return;
            }
            source.block("decode(typeName, payload) {", "},", |source| {
                source.block("switch (typeName) {", "}", |source| {
                    for error in declared {
                        source.line(format!("case \"{}\":", error.full_name()));
                        source.indent();
                        source.line("return {");
                        source.indent();
                        source.line(format!("type: \"{}\",", variant_of(error)));
                        source.line(format!(
                            "error: protobuf.fromBinary({}, payload),",
                            messages.schema_of(error)
                        ));
                        source.dedent();
                        source.line("};");
                        source.dedent();
                    }
                    source.line("default:");
                    source.indent();
                    source.line("return undefined;");
                    source.dedent();
                });
            });
            source.block("encode(error) {", "},", |source| {
                source.block("switch (error.type) {", "}", |source| {
                    for error in declared {
                        source.line(format!("case \"{}\":", variant_of(error)));
                        source.indent();
                        source.line("return {");
                        source.indent();
                        source.line(format!("typeName: \"{}\",", error.full_name()));
                        source.line(format!(
                            "payload: protobuf.toBinary({}, error.error),",
                            messages.schema_of(error)
                        ));
                        source.dedent();
                        source.line("};");
                        source.dedent();
                    }
                });
            });
        },
    );
}

fn op_declaration(service: &Service, op: &Op, messages: &Messages, source: &mut Source) {
    let factory = match op.shape() {
        Shape::Unary => "unaryOp",
        Shape::Broadcast => "broadcastOp",
        Shape::RequestStream => "requestStreamOp",
        Shape::StreamRequest => "streamRequestOp",
        Shape::Channel => "channelOp",
    };
    source.block(
        &format!("const {} = sdk.{factory}({{", op_of(service, op)),
        "});",
        |source| {
            source.line(format!(
                "id: {}.{},",
                names::type_name(service.name()),
                names::constant_name(op.method())
            ));
            source.line("contentHash: CONTENT_HASH,");
            source.line(format!(
                "requestType: \"{}\",",
                op.request_type().full_name()
            ));
            source.line(format!(
                "request: {},",
                messages.schema_of(op.request_type())
            ));
            source.line(format!(
                "response: {},",
                messages.schema_of(op.response_type())
            ));
            source.line(format!("errors: {},", errors_of(service, op)));
            if op.delivers_at_least_once() {
                source.line("atLeastOnce: true,");
                if op.requires_a_generated_key_in_header() {
                    source.line("keying: \"generated\",");
                } else if op.key_field().is_some() {
                    source.line("keying: \"request\",");
                }
            } else if op.takes_key_from_header() {
                source.line("keying: \"header\",");
            }
            if let Some((key, terms)) = op
                .key_field()
                .and_then(|key| empty_terms(key).map(|terms| (key, terms)))
            {
                key_field(key, &terms, &messages.type_of(op.request_type()), source);
            }
            if op.caller_targets_group() {
                source.line("targetsGroup: true,");
            }
            if op.is_deprecated() {
                source.line("deprecated: true,");
            }
        },
    );
}

fn key_field(key: &KeyField, terms: &[String], request: &str, source: &mut Source) {
    source.block("keyField: {", "},", |source| {
        source.line(format!("path: \"{}\",", key.path()));
        let head = format!("isEmpty: (request: {request}) =>");
        if terms.len() <= TERMS_ON_ONE_LINE {
            source.line(format!("{head} {},", terms.join(" || ")));
        } else {
            source.line(head);
            source.indent();
            let last = terms.len() - 1;
            for (position, term) in terms.iter().enumerate() {
                source.line(format!(
                    "{term}{}",
                    if position == last { "," } else { " ||" }
                ));
            }
            source.dedent();
        }
    });
}

/// The conditions, any of which holds when the key field is absent or empty, or nothing for a key no
/// request can leave empty.
fn empty_terms(key: &KeyField) -> Option<Vec<String>> {
    let mut terms: Vec<String> = Vec::new();
    let mut holder = "request".to_owned();
    for (message, place) in key.messages().iter().zip(key.places()) {
        if let Some(oneof) = place.oneof() {
            let group = format!("{holder}.{}", names::field_name(oneof));
            terms.push(format!(
                "{group}.case !== \"{}\"",
                names::oneof_case(message)
            ));
            holder = format!("{group}.value");
        } else {
            holder = format!("{holder}.{}", names::field_name(message));
            terms.push(format!("{holder} === undefined"));
        }
    }
    if let Some(term) = empty_leaf(&holder, key.leaf()) {
        terms.extend(term);
    }
    (!terms.is_empty()).then_some(terms)
}

fn empty_leaf(holder: &str, leaf: &KeyFieldLeaf) -> Option<Vec<String>> {
    if let Some(oneof) = leaf.oneof() {
        return Some(empty_oneof_member(holder, oneof, leaf));
    }
    let field = format!("{holder}.{}", names::field_name(leaf.name()));
    let value = match leaf.kind() {
        ScalarKind::Text => format!("{field} === \"\""),
        ScalarKind::Bytes => format!("{field}.length === 0"),
        ScalarKind::Integer => {
            return leaf
                .has_explicit_presence()
                .then(|| vec![format!("{field} === undefined")]);
        }
    };
    Some(if leaf.has_explicit_presence() {
        vec![format!("{field} === undefined"), value]
    } else {
        vec![value]
    })
}

/// A member of a `oneof` is absent unless the `oneof`'s case is the member, and then its value is read
/// as a field of its kind.
fn empty_oneof_member(holder: &str, oneof: &str, leaf: &KeyFieldLeaf) -> Vec<String> {
    let group = format!("{holder}.{}", names::field_name(oneof));
    let mut terms = vec![format!(
        "{group}.case !== \"{}\"",
        names::oneof_case(leaf.name())
    )];
    match leaf.kind() {
        ScalarKind::Text => terms.push(format!("{group}.value === \"\"")),
        ScalarKind::Bytes => terms.push(format!("{group}.value.length === 0")),
        ScalarKind::Integer => {}
    }
    terms
}

fn client(service: &Service, messages: &Messages, source: &mut Source) {
    source.block(
        &format!("export class {} {{", client_of(service)),
        "}",
        |source| {
            source.line("readonly #ostrel: sdk.Ostrel;");
            source.blank();
            source.block("constructor(ostrel: sdk.Ostrel) {", "}", |source| {
                source.line("this.#ostrel = ostrel;");
            });
            for op in service.ops() {
                client_op(service, op, messages, source);
            }
        },
    );
}

fn deprecated(op: &Op, source: &mut Source) {
    if op.is_deprecated() {
        source.line(format!(
            "/** @deprecated the contract deprecates `{}` */",
            op.id()
        ));
    }
}

/// A method that takes a request and the options of the call, in the generic form every unary entry
/// point has, so that `throwOnError` can change what it answers.
fn generic_method(
    source: &mut Source,
    op: &Op,
    name: &str,
    parameters: &[String],
    outcome: &str,
    delegate: &str,
    arguments: &str,
) {
    source.blank();
    deprecated(op, source);
    source.block(
        &format!("{name}<O extends sdk.CallOptions = sdk.CallOptions>("),
        "",
        |source| {
            for parameter in parameters {
                source.line(format!("{parameter},"));
            }
            source.line("options?: O,");
        },
    );
    source.block(&format!("): Promise<{outcome}> {{"), "}", |source| {
        source.line(format!("return this.#ostrel.{delegate}({arguments});"));
    });
}

fn client_op(service: &Service, op: &Op, messages: &Messages, source: &mut Source) {
    let request = messages.type_of(op.request_type());
    let response = messages.type_of(op.response_type());
    let name = names::method_name(op.method());
    let camel = names::type_name(op.method());
    let declared = error_of(service, op);
    let constant = op_of(service, op);
    match op.shape() {
        Shape::Unary => {
            let parameters = [format!("request: {request}")];
            generic_method(
                source,
                op,
                &name,
                &parameters,
                &format!("sdk.Outcome<{response}, {declared}, O>"),
                "call",
                &format!("{constant}, request, options"),
            );
            generic_method(
                source,
                op,
                &format!("start{camel}"),
                &parameters,
                &format!("sdk.StartOutcome<{response}, {declared}, O>"),
                "start",
                &format!("{constant}, request, options"),
            );
            generic_method(
                source,
                op,
                &format!("attach{camel}"),
                &["callId: string".to_owned()],
                &format!("sdk.AttachOutcome<{response}, {declared}, O>"),
                "attach",
                &format!("{constant}, callId, options"),
            );
        }
        Shape::Broadcast | Shape::RequestStream | Shape::StreamRequest | Shape::Channel => {
            multi_part_methods(service, op, messages, source);
        }
    }
}

/// The methods of a Broadcast op and of the three streaming ops, which take no `throwOnError`.
fn multi_part_methods(service: &Service, op: &Op, messages: &Messages, source: &mut Source) {
    let request = messages.type_of(op.request_type());
    let response = messages.type_of(op.response_type());
    let name = names::method_name(op.method());
    let declared = error_of(service, op);
    let constant = op_of(service, op);
    match op.shape() {
        Shape::Unary => {}
        Shape::Broadcast => {
            for (label, result, delegate) in [
                (
                    format!("{name}Branches"),
                    format!("sdk.Branches<{response}, {declared}>"),
                    "branches",
                ),
                (
                    format!("{name}Collect"),
                    format!("sdk.Collected<{response}, {declared}>"),
                    "collect",
                ),
            ] {
                source.blank();
                deprecated(op, source);
                source.block(
                    &format!(
                        "{label}(request: {request}, options?: sdk.CallOptions): Promise<{result}> {{"
                    ),
                    "}",
                    |source| {
                        source.line(format!(
                            "return this.#ostrel.{delegate}({constant}, request, options);"
                        ));
                    },
                );
            }
        }
        Shape::RequestStream => {
            source.blank();
            deprecated(op, source);
            source.block(
                &format!(
                    "{name}(request: {request}, options?: sdk.CallOptions): sdk.ServerStream<{response}, {declared}> {{"
                ),
                "}",
                |source| {
                    source.line(format!(
                        "return this.#ostrel.requestStream({constant}, request, options);"
                    ));
                },
            );
        }
        Shape::StreamRequest | Shape::Channel => {
            let (result, delegate) = if op.shape() == Shape::StreamRequest {
                (
                    format!("sdk.ClientStream<{request}, {response}, {declared}>"),
                    "streamRequest",
                )
            } else {
                (
                    format!("sdk.BidiStream<{request}, {response}, {declared}>"),
                    "channel",
                )
            };
            source.blank();
            deprecated(op, source);
            source.block(
                &format!("{name}(options?: sdk.CallOptions, first?: {request}): {result} {{"),
                "}",
                |source| {
                    source.line(format!(
                        "return this.#ostrel.{delegate}({constant}, options, first);"
                    ));
                },
            );
        }
    }
}

fn handler(service: &Service, messages: &Messages, source: &mut Source) {
    source.block(
        &format!("export interface {} {{", handler_of(service)),
        "}",
        |source| {
            for op in service.ops() {
                let request = messages.type_of(op.request_type());
                let response = messages.type_of(op.response_type());
                let name = names::method_name(op.method());
                let declared = format!("sdk.Declared<{}>", error_of(service, op));
                source.line(match op.shape() {
                    Shape::Unary | Shape::Broadcast => format!(
                        "{name}(ctx: sdk.Ctx, request: {request}): Promise<{response} | {declared}>;"
                    ),
                    Shape::RequestStream => format!(
                        "{name}(ctx: sdk.Ctx, request: {request}, out: sdk.Sender<{response}>): Promise<void | {declared}>;"
                    ),
                    Shape::StreamRequest => format!(
                        "{name}(ctx: sdk.Ctx, items: sdk.Incoming<{request}>): Promise<{response} | {declared}>;"
                    ),
                    Shape::Channel => format!(
                        "{name}(ctx: sdk.Ctx, items: sdk.Incoming<{request}>, out: sdk.Sender<{response}>): Promise<void | {declared}>;"
                    ),
                });
            }
        },
    );
    source.blank();
    source.block(
        &format!(
            "export function {}(handler: {}): sdk.Handlers {{",
            handlers_of(service),
            handler_of(service)
        ),
        "}",
        |source| {
            source.block(
                "return sdk.handlers(CONTENT_HASH, DESCRIPTOR_SET, [",
                "]);",
                |source| {
                    for op in service.ops() {
                        let op_name = op_of(service, op);
                        let name = names::method_name(op.method());
                        source.line(match op.shape() {
                            Shape::Unary | Shape::Broadcast => format!(
                                "sdk.unaryHandler({op_name}, (ctx, request) => handler.{name}(ctx, request)),"
                            ),
                            Shape::RequestStream => format!(
                                "sdk.requestStreamHandler({op_name}, (ctx, request, out) => handler.{name}(ctx, request, out)),"
                            ),
                            Shape::StreamRequest => format!(
                                "sdk.streamRequestHandler({op_name}, (ctx, items) => handler.{name}(ctx, items)),"
                            ),
                            Shape::Channel => format!(
                                "sdk.channelHandler({op_name}, (ctx, items, out) => handler.{name}(ctx, items, out)),"
                            ),
                        });
                    }
                },
            );
        },
    );
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
