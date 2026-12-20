//! The Python emitter: the module a `lang=python` invocation answers with.
//!
//! The messages are the official generator's `_pb2` classes, which the user generates alongside, so a stub
//! imports each module under an alias and no import can collide with a name of the contract. What the stub
//! holds is declarative, as in Java and TypeScript: each op is one value the runtime calls and serves. The
//! stub checks the runtime it was generated for when it is imported.

mod names;

use crate::base64;
use crate::contract::{
    Contract, KeyField, KeyFieldLeaf, MessageType, Op, ScalarKind, Service, Shape,
};
use crate::generated::{GeneratedFile, REQUIRED_RUNTIME};
use crate::keywords::PYTHON;
use crate::naming::{NameError, Scope, check_variants};
use crate::parameters::is_identifier;
use crate::parameters::{Language, PythonStubParameters};
use crate::source::Source;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PythonStubError {
    #[error(transparent)]
    Name(#[from] NameError),
}

/// What a module of a stub declares besides what it generates per service, and the builtin the generated
/// code names unqualified.
const RESERVED_ITEMS: [&str; 4] = [
    "CONTENT_HASH",
    "DESCRIPTOR_SET",
    "DeprecationWarning",
    "REQUIRED_RUNTIME",
];

/// How many characters of base64 one string literal of the descriptor set holds.
const CHARACTERS_PER_LITERAL: usize = 76;

/// The longest line a signature may take before it is written one parameter to a line.
const LONGEST_LINE: usize = 88;

/// The most terms of an emptiness test that stay on the line of `return`.
const TERMS_ON_ONE_LINE: usize = 2;

/// The module of `contract`, beside the module of its first file.
pub fn generate(
    contract: &Contract,
    parameters: &PythonStubParameters,
) -> Result<Vec<GeneratedFile>, PythonStubError> {
    check_names(contract)?;
    let prefix = prefix_of(parameters);
    let first = contract
        .sources()
        .first()
        .map_or_else(String::new, |source| source.name().to_owned());
    Ok(vec![GeneratedFile::new(
        names::stub_path(&prefix, &first),
        module_source(contract, &prefix),
    )])
}

fn prefix_of(parameters: &PythonStubParameters) -> String {
    parameters
        .package()
        .map_or_else(String::new, |package| package.as_str().to_owned())
}

fn qualified(contract: &Contract, service: &Service) -> String {
    format!("{}.{}", contract.package(), service.name())
}

fn prefix(service: &Service, op: &Op) -> String {
    format!(
        "{}_{}",
        names::method_name(service.name()),
        names::method_name(op.method())
    )
}

fn error_base_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Error",
        names::type_name(service.name()),
        names::type_name(op.method())
    )
}

fn error_class_of(service: &Service, op: &Op, declared: &MessageType) -> String {
    format!(
        "{}{}{}",
        names::type_name(service.name()),
        names::type_name(op.method()),
        variant_of(declared)
    )
}

fn op_of(service: &Service, op: &Op) -> String {
    format!("_{}_op", prefix(service, op))
}

fn key_check_of(service: &Service, op: &Op) -> String {
    format!("_{}_key_is_empty", prefix(service, op))
}

fn client_of(service: &Service) -> String {
    format!("{}Client", names::type_name(service.name()))
}

fn handler_of(service: &Service) -> String {
    format!("{}Handler", names::type_name(service.name()))
}

fn handlers_of(service: &Service) -> String {
    format!("{}_handlers", names::method_name(service.name()))
}

/// The tag of a declared error among its siblings: the name of its message.
fn variant_of(declared: &MessageType) -> String {
    declared.nesting().last().cloned().unwrap_or_default()
}

/// The methods of a client an op generates, in the order they are declared.
fn client_methods(op: &Op) -> Vec<String> {
    let method = names::method_name(op.method());
    match op.shape() {
        Shape::Unary => vec![
            method.clone(),
            format!("start_{method}"),
            format!("attach_{method}"),
        ],
        Shape::Broadcast => vec![format!("{method}_branches"), format!("{method}_collect")],
        Shape::RequestStream | Shape::StreamRequest | Shape::Channel => vec![method],
    }
}

/// Refuses a contract whose names Python cannot keep apart, before a line is written.
fn check_names(contract: &Contract) -> Result<(), NameError> {
    check_module_paths(contract)?;
    let mut module = Scope::new(Language::Python, PYTHON, &RESERVED_ITEMS);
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
        let mut client = Scope::new(Language::Python, PYTHON, &[]);
        let mut handler = Scope::new(Language::Python, PYTHON, &[]);
        for op in service.ops() {
            let element = op.id().to_string();
            for name in client_methods(op) {
                client.claim(name, &element)?;
            }
            handler.claim(names::method_name(op.method()), &element)?;
            check_variants(op.id(), op.declared_errors(), variant_of)?;
            module.claim(error_base_of(service, op), &element)?;
            module.claim(op_of(service, op), &element)?;
            for declared in op.declared_errors() {
                module.claim(error_class_of(service, op, declared), &element)?;
            }
        }
    }
    Ok(())
}

/// Refuses a proto file whose module the stub could not import by a `from <directories> import <file>_pb2`:
/// a directory that is a keyword, and a directory or file name that is no identifier (a digit first, a dot,
/// a space). The same test as `python_package`'s, applied after the generator's own `-` to `_`; a file name
/// that is a keyword is safe, its module ending in `_pb2`.
fn check_module_paths(contract: &Contract) -> Result<(), NameError> {
    let files = message_files(contract).into_iter().chain(
        contract
            .sources()
            .first()
            .map(|source| source.name().to_owned()),
    );
    for file in files {
        let (directories, name) = file.rsplit_once('/').unwrap_or(("", file.as_str()));
        let stem = name.strip_suffix(".proto").unwrap_or(name);
        let segments = directories
            .split('/')
            .filter(|segment| !segment.is_empty())
            .map(|segment| (segment, true))
            .chain([(stem, false)]);
        for (segment, is_directory) in segments {
            let module = segment.replace('-', "_");
            let name = segment.to_owned();
            let element = file.clone();
            if !is_identifier(&module, |_| false) {
                return Err(NameError::NotAnIdentifier {
                    language: Language::Python,
                    name,
                    element,
                });
            }
            if is_directory && PYTHON.contains(&module.as_str()) {
                return Err(NameError::Keyword {
                    language: Language::Python,
                    name,
                    element,
                });
            }
        }
    }
    Ok(())
}

/// The message modules the stub imports, by file name, each with the alias its classes are reached through.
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

struct Messages {
    files: Vec<String>,
}

impl Messages {
    fn type_of(&self, message: &MessageType) -> String {
        let position = self
            .files
            .iter()
            .position(|file| file == message.file())
            .unwrap_or_default();
        format!("_pb{position}.{}", names::message_type(message.nesting()))
    }
}

fn two_blank_lines(source: &mut Source) {
    source.blank();
    source.blank();
}

fn module_source(contract: &Contract, prefix: &str) -> String {
    let messages = Messages {
        files: message_files(contract),
    };
    let mut source = Source::new("    ");
    source.line(format!(
        "# Generated by protoc-gen-ostrel from the contract `{}`. Do not edit.",
        contract.package()
    ));
    source.blank();
    imports(contract, prefix, &messages, &mut source);
    source.blank();
    runtime_requirement(contract, &mut source);
    for service in contract.services() {
        two_blank_lines(&mut source);
        op_ids(contract, service, &mut source);
        for op in service.ops() {
            two_blank_lines(&mut source);
            declared_errors(contract, service, op, &messages, &mut source);
        }
        for op in service.ops() {
            two_blank_lines(&mut source);
            op_declaration(service, op, &messages, &mut source);
        }
        two_blank_lines(&mut source);
        client(contract, service, &messages, &mut source);
        two_blank_lines(&mut source);
        handler(service, &messages, &mut source);
        two_blank_lines(&mut source);
        handlers(service, &mut source);
    }
    source.finish()
}

fn imports(contract: &Contract, prefix: &str, messages: &Messages, source: &mut Source) {
    source.line("from __future__ import annotations");
    source.blank();
    source.line("import abc as _abc");
    source.line("import base64 as _base64");
    if contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .any(Op::is_deprecated)
    {
        source.line("import warnings as _warnings");
    }
    source.line("from typing import Final as _Final");
    source.line("from typing import Unpack as _Unpack");
    source.blank();
    source.line("import ostrel as _sdk");
    for (position, file) in messages.files.iter().enumerate() {
        let (parent, module) = names::message_import(prefix, file);
        if parent.is_empty() {
            source.line(format!("import {module} as _pb{position}"));
        } else {
            source.line(format!("from {parent} import {module} as _pb{position}"));
        }
    }
}

fn runtime_requirement(contract: &Contract, source: &mut Source) {
    source.line(format!(
        "CONTENT_HASH: _Final = \"{}\"",
        contract.descriptor_set().content_hash()
    ));
    source.line(format!("REQUIRED_RUNTIME: _Final = \"{REQUIRED_RUNTIME}\""));
    source.blank();
    source.line("_sdk.require_runtime(REQUIRED_RUNTIME)");
    source.blank();
    source.block(
        "DESCRIPTOR_SET: _Final = _base64.b64decode(",
        ")",
        |source| {
            let encoded = base64::encode(contract.descriptor_set().as_bytes());
            for chunk in encoded.as_bytes().chunks(CHARACTERS_PER_LITERAL) {
                source.line(format!("\"{}\"", String::from_utf8_lossy(chunk)));
            }
        },
    );
}

fn op_ids(contract: &Contract, service: &Service, source: &mut Source) {
    source.block(
        &format!("class {}:", names::type_name(service.name())),
        "",
        |source| {
            source.line(format!(
                "\"\"\"The ops of the service `{}`.\"\"\"",
                qualified(contract, service)
            ));
            source.blank();
            for op in service.ops() {
                source.line(format!(
                    "{}: _Final = \"{}\"",
                    names::constant_name(op.method()),
                    op.id()
                ));
            }
        },
    );
}

fn declared_errors(
    contract: &Contract,
    service: &Service,
    op: &Op,
    messages: &Messages,
    source: &mut Source,
) {
    let base = error_base_of(service, op);
    source.block(
        &format!("class {base}(_sdk.DeclaredError):"),
        "",
        |source| {
            source.line(format!("\"\"\"The errors `{}` declares.\"\"\"", op.id()));
        },
    );
    for declared in op.declared_errors() {
        two_blank_lines(source);
        let message = messages.type_of(declared);
        source.block(
            &format!(
                "class {}({base}, _sdk.Declared[{message}]):",
                error_class_of(service, op, declared)
            ),
            "",
            |source| {
                source.line(format!(
                    "\"\"\"`{}`, which `{}` declares.\"\"\"",
                    declared.full_name(),
                    op.id()
                ));
                source.blank();
                source.line(format!("type_name = \"{}\"", declared.full_name()));
                source.line(format!("message_type = {message}"));
            },
        );
    }
    let _ = contract;
}

fn op_declaration(service: &Service, op: &Op, messages: &Messages, source: &mut Source) {
    let terms = op.key_field().and_then(empty_terms);
    if let (Some(key), Some(terms)) = (op.key_field(), &terms) {
        key_check(service, op, key, terms, messages, source);
        two_blank_lines(source);
    }
    let factory = match op.shape() {
        Shape::Unary => "UnaryOp",
        Shape::Broadcast => "BroadcastOp",
        Shape::RequestStream => "RequestStreamOp",
        Shape::StreamRequest => "StreamRequestOp",
        Shape::Channel => "ChannelOp",
    };
    let request = messages.type_of(op.request_type());
    let response = messages.type_of(op.response_type());
    source.line(format!("{} = _sdk.{factory}[", op_of(service, op)));
    source.indent();
    source.line(format!(
        "{request}, {response}, {}",
        error_base_of(service, op)
    ));
    source.dedent();
    source.line("](");
    source.indent();
    source.line(format!(
        "id={}.{},",
        names::type_name(service.name()),
        names::constant_name(op.method())
    ));
    source.line("content_hash=CONTENT_HASH,");
    source.line(format!(
        "request_type_name=\"{}\",",
        op.request_type().full_name()
    ));
    source.line(format!("request={request},"));
    source.line(format!("response={response},"));
    source.line(format!("errors={},", error_tuple(service, op)));
    if op.delivers_at_least_once() {
        source.line("at_least_once=True,");
        if op.requires_a_generated_key_in_header() {
            source.line("keying=\"generated\",");
        } else if op.key_field().is_some() {
            source.line("keying=\"request\",");
        }
    } else if op.takes_key_from_header() {
        source.line("keying=\"header\",");
    }
    if let (Some(key), Some(_)) = (op.key_field(), &terms) {
        source.line(format!(
            "key_field=_sdk.KeyField(path=\"{}\", is_empty={}),",
            key.path(),
            key_check_of(service, op)
        ));
    }
    if op.caller_targets_group() {
        source.line("targets_group=True,");
    }
    if op.is_deprecated() {
        source.line("deprecated=True,");
    }
    source.dedent();
    source.line(")");
}

fn error_tuple(service: &Service, op: &Op) -> String {
    let classes: Vec<String> = op
        .declared_errors()
        .iter()
        .map(|declared| error_class_of(service, op, declared))
        .collect();
    match classes.as_slice() {
        [] => "()".to_owned(),
        [only] => format!("({only},)"),
        _ => format!("({})", classes.join(", ")),
    }
}

fn key_check(
    service: &Service,
    op: &Op,
    key: &KeyField,
    terms: &[String],
    messages: &Messages,
    source: &mut Source,
) {
    let _ = key;
    source.block(
        &format!(
            "def {}(request: {}) -> bool:",
            key_check_of(service, op),
            messages.type_of(op.request_type())
        ),
        "",
        |source| {
            if terms.len() <= TERMS_ON_ONE_LINE {
                source.line(format!("return {}", terms.join(" or ")));
            } else {
                source.block("return (", ")", |source| {
                    for (position, term) in terms.iter().enumerate() {
                        source.line(if position == 0 {
                            term.clone()
                        } else {
                            format!("or {term}")
                        });
                    }
                });
            }
        },
    );
}

/// The conditions, any of which holds when the key field is absent or empty, or nothing for a key no
/// request can leave empty.
fn empty_terms(key: &KeyField) -> Option<Vec<String>> {
    let mut terms: Vec<String> = Vec::new();
    let mut holder = "request".to_owned();
    for message in key.messages() {
        terms.push(format!("not {holder}.HasField(\"{message}\")"));
        holder = names::field_access(&holder, message);
    }
    terms.extend(empty_leaf(&holder, key.leaf()));
    (!terms.is_empty()).then_some(terms)
}

fn empty_leaf(holder: &str, leaf: &KeyFieldLeaf) -> Option<String> {
    match leaf.kind() {
        ScalarKind::Text => Some(format!(
            "{} == \"\"",
            names::field_access(holder, leaf.name())
        )),
        ScalarKind::Bytes => Some(format!(
            "{} == b\"\"",
            names::field_access(holder, leaf.name())
        )),
        ScalarKind::Integer => leaf
            .has_explicit_presence()
            .then(|| format!("not {holder}.HasField(\"{}\")", leaf.name())),
    }
}

struct Method {
    name: String,
    parameters: Vec<String>,
    result: String,
    asynchronous: bool,
    call: String,
}

fn method(source: &mut Source, op: &Op, method: &Method) {
    source.blank();
    let keyword = if method.asynchronous {
        "async def"
    } else {
        "def"
    };
    source.block(&format!("{keyword} {}(", method.name), "", |source| {
        source.line("self,");
        for parameter in &method.parameters {
            source.line(format!("{parameter},"));
        }
        source.line("**options: _Unpack[_sdk.CallOptions],");
    });
    source.line(format!(") -> {}:", method.result));
    source.indent();
    if op.is_deprecated() {
        source.block("_warnings.warn(", ")", |source| {
            source.line(format!("\"the contract deprecates `{}`\",", op.id()));
            source.line("DeprecationWarning,");
            source.line("stacklevel=2,");
        });
    }
    source.line(format!(
        "return {}self._ostrel.{}",
        if method.asynchronous { "await " } else { "" },
        method.call
    ));
    source.dedent();
}

fn client(contract: &Contract, service: &Service, messages: &Messages, source: &mut Source) {
    source.block(&format!("class {}:", client_of(service)), "", |source| {
        source.line(format!(
            "\"\"\"A caller's client of the service `{}`.\"\"\"",
            qualified(contract, service)
        ));
        source.blank();
        source.block(
            "def __init__(self, ostrel: _sdk.Ostrel) -> None:",
            "",
            |source| {
                source.line("self._ostrel = ostrel");
            },
        );
        for op in service.ops() {
            client_op(service, op, messages, source);
        }
    });
}

fn client_op(service: &Service, op: &Op, messages: &Messages, source: &mut Source) {
    let request = messages.type_of(op.request_type());
    let response = messages.type_of(op.response_type());
    let name = names::method_name(op.method());
    let constant = op_of(service, op);
    let request_parameter = format!("request: {request}");
    let awaited: Vec<(String, String, String, String)> = match op.shape() {
        Shape::Unary => vec![
            (
                name.clone(),
                request_parameter.clone(),
                response.clone(),
                format!("call({constant}, request, **options)"),
            ),
            (
                format!("start_{name}"),
                request_parameter,
                format!("_sdk.CallHandle[{response}]"),
                format!("start({constant}, request, **options)"),
            ),
            (
                format!("attach_{name}"),
                "call_id: str".to_owned(),
                format!("_sdk.Attachment[{response}]"),
                format!("attach({constant}, call_id, **options)"),
            ),
        ],
        Shape::Broadcast => vec![
            (
                format!("{name}_branches"),
                request_parameter.clone(),
                format!("_sdk.Branches[{response}]"),
                format!("branches({constant}, request, **options)"),
            ),
            (
                format!("{name}_collect"),
                request_parameter,
                format!("_sdk.Collected[{response}]"),
                format!("collect({constant}, request, **options)"),
            ),
        ],
        Shape::RequestStream | Shape::StreamRequest | Shape::Channel => Vec::new(),
    };
    for (name, parameter, result, call) in awaited {
        let asynchronous = Method {
            name,
            parameters: vec![parameter],
            result,
            asynchronous: true,
            call,
        };
        method(source, op, &asynchronous);
    }
    match op.shape() {
        Shape::Unary | Shape::Broadcast => {}
        Shape::RequestStream => {
            let call = format!("request_stream({constant}, request, **options)");
            method(
                source,
                op,
                &Method {
                    name,
                    parameters: vec![format!("request: {request}")],
                    result: format!("_sdk.ServerStream[{response}]"),
                    asynchronous: false,
                    call,
                },
            );
        }
        Shape::StreamRequest | Shape::Channel => {
            let (result, delegate) = if op.shape() == Shape::StreamRequest {
                (
                    format!("_sdk.ClientStream[{request}, {response}]"),
                    "stream_request",
                )
            } else {
                (format!("_sdk.BidiStream[{request}, {response}]"), "channel")
            };
            let call = format!("{delegate}({constant}, first=first, **options)");
            method(
                source,
                op,
                &Method {
                    name,
                    parameters: vec!["*".to_owned(), format!("first: {request} | None = None")],
                    result,
                    asynchronous: false,
                    call,
                },
            );
        }
    }
}

fn handler_signature(op: &Op, messages: &Messages) -> (Vec<String>, String) {
    let request = messages.type_of(op.request_type());
    let response = messages.type_of(op.response_type());
    let ctx = "ctx: _sdk.Ctx".to_owned();
    let items = format!("items: _sdk.Incoming[{request}]");
    let out = format!("out: _sdk.Sender[{response}]");
    match op.shape() {
        Shape::Unary | Shape::Broadcast => (vec![ctx, format!("request: {request}")], response),
        Shape::RequestStream => (
            vec![ctx, format!("request: {request}"), out],
            "None".to_owned(),
        ),
        Shape::StreamRequest => (vec![ctx, items], response),
        Shape::Channel => (vec![ctx, items, out], "None".to_owned()),
    }
}

fn handler(service: &Service, messages: &Messages, source: &mut Source) {
    source.block(
        &format!("class {}(_abc.ABC):", handler_of(service)),
        "",
        |source| {
            source.line(
                "\"\"\"What a responder implements to serve the service: one method per op.\"\"\"",
            );
            for op in service.ops() {
                source.blank();
                source.line("@_abc.abstractmethod");
                let name = names::method_name(op.method());
                let (parameters, result) = handler_signature(op, messages);
                let one_line = format!(
                    "    async def {name}(self, {}) -> {result}: ...",
                    parameters.join(", ")
                );
                if one_line.len() <= LONGEST_LINE {
                    source.line(format!(
                        "async def {name}(self, {}) -> {result}: ...",
                        parameters.join(", ")
                    ));
                } else {
                    source.block(&format!("async def {name}("), "", |source| {
                        source.line("self,");
                        for parameter in &parameters {
                            source.line(format!("{parameter},"));
                        }
                    });
                    source.line(format!(") -> {result}: ..."));
                }
            }
        },
    );
}

fn handlers(service: &Service, source: &mut Source) {
    source.block(
        &format!(
            "def {}(handler: {}) -> _sdk.Handlers:",
            handlers_of(service),
            handler_of(service)
        ),
        "",
        |source| {
            source.line(
                "\"\"\"The handlers of every op of the service, which a responder serves.\"\"\"",
            );
            source.block("return _sdk.Handlers(", ")", |source| {
                source.line("content_hash=CONTENT_HASH,");
                source.line("descriptor_set=DESCRIPTOR_SET,");
                source.block("entries=[", "],", |source| {
                    for op in service.ops() {
                        let factory = match op.shape() {
                            Shape::Unary | Shape::Broadcast => "unary_handler",
                            Shape::RequestStream => "request_stream_handler",
                            Shape::StreamRequest => "stream_request_handler",
                            Shape::Channel => "channel_handler",
                        };
                        source.line(format!(
                            "_sdk.{factory}({}, handler.{}),",
                            op_of(service, op),
                            names::method_name(op.method())
                        ));
                    }
                });
            });
        },
    );
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
