//! The Rust emitter: the stub a `lang=rust` invocation answers with.
//!
//! The stub is read by the people who call the contract, so it is written as they would write it: no
//! attribute silences a lint in it, no path it names can fail to parse at runtime, and nothing in it
//! panics. Every item is named after the service it belongs to, so two services of one contract that
//! share an op name never collide.

mod names;

use ostrel_proto::identifiers::OpId;

use crate::contract::{Contract, KeyField, KeyFieldLeaf, MessageType, Op, ScalarKind, Service};
use crate::parameters::{MessagesPath, RustStubParameters};

/// One file of the plugin's response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedFile {
    name: String,
    content: String,
}

impl GeneratedFile {
    /// The path of the file, relative to the output directory `protoc` was given.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn content(&self) -> &str {
        &self.content
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RustStubError {
    #[error("`{first}` and `{second}` both generate the Rust item `{name}`")]
    ClashingItems {
        name: String,
        first: String,
        second: String,
    },
    #[error(
        "`{element}` generates the Rust item `{name}`, which every stub of this plugin declares"
    )]
    ReservedItem { name: String, element: String },
    #[error(
        "`{op}` declares `{first}` and `{second}`, which both become the variant `{}`",
        variant_of_name(first)
    )]
    ClashingDeclaredErrors {
        op: OpId,
        first: String,
        second: String,
    },
}

/// The widest line the emitter writes before it wraps, as `rustfmt` counts it.
const WIDTH: usize = 100;

/// The versions of the runtime a stub is generated for: this release and every later one that cannot
/// change the gateway protocol, which semver's caret already means.
const REQUIRED_RUNTIME: &str = concat!("^", env!("CARGO_PKG_VERSION"));

/// The items every stub declares, which no contract's own name may take.
const RESERVED_ITEMS: [&str; 7] = [
    "CONTENT_HASH",
    "REQUIRED_RUNTIME",
    "DESCRIPTOR_SET",
    "CallOptions",
    "UnreadableResult",
    "MissingIdempotencyKey",
    "completed",
];

/// The stub of `contract` and the file carrying its canonical descriptor set.
pub fn generate(
    contract: &Contract,
    parameters: &RustStubParameters,
) -> Result<Vec<GeneratedFile>, RustStubError> {
    check_names(contract)?;
    Ok(vec![
        GeneratedFile {
            name: stub_file(contract),
            content: stub_source(contract, parameters.messages_path()),
        },
        GeneratedFile {
            name: descriptor_file(contract),
            content: descriptor_source(contract),
        },
    ])
}

fn stub_file(contract: &Contract) -> String {
    format!("{}.ostrel.rs", contract.package())
}

fn descriptor_file(contract: &Contract) -> String {
    format!("{}.ostrel.descriptor.rs", contract.package())
}

/// Refuses a contract whose names the Rust mapping cannot keep apart, before a line is written.
fn check_names(contract: &Contract) -> Result<(), RustStubError> {
    let mut items: Vec<(String, String)> = Vec::new();
    for service in contract.services() {
        let element = format!("{}.{}", contract.package(), service.name());
        for name in [namespace_of(service), client_of(service)] {
            claim(&mut items, name, element.clone())?;
        }
        for op in service.ops() {
            let element = op.id().to_string();
            for name in [
                call_of(service, op),
                error_of(service, op),
                decoder_of(service, op),
            ] {
                claim(&mut items, name, element.clone())?;
            }
            check_declared_errors(op)?;
        }
    }
    Ok(())
}

fn claim(
    items: &mut Vec<(String, String)>,
    name: String,
    element: String,
) -> Result<(), RustStubError> {
    if RESERVED_ITEMS.contains(&name.as_str()) {
        return Err(RustStubError::ReservedItem { name, element });
    }
    if let Some((_, first)) = items.iter().find(|(taken, _)| *taken == name) {
        return Err(RustStubError::ClashingItems {
            name,
            first: first.clone(),
            second: element,
        });
    }
    items.push((name, element));
    Ok(())
}

fn check_declared_errors(op: &Op) -> Result<(), RustStubError> {
    let mut variants: Vec<(String, &str)> = Vec::new();
    for declared in op.declared_errors() {
        let variant = variant_of(declared);
        if let Some((_, first)) = variants.iter().find(|(taken, _)| *taken == variant) {
            return Err(RustStubError::ClashingDeclaredErrors {
                op: op.id().clone(),
                first: (*first).to_owned(),
                second: declared.full_name().to_owned(),
            });
        }
        variants.push((variant, declared.full_name()));
    }
    Ok(())
}

fn stub_source(contract: &Contract, messages: &MessagesPath) -> String {
    let mut blocks = vec![
        header(contract),
        vec![format!("include!({:?});", descriptor_file(contract))],
        imports(contract),
        content_hash(contract),
        required_runtime(),
        call_options(contract),
        unreadable_result(),
    ];
    if contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .any(|op| op.key_field().is_some())
    {
        blocks.push(missing_idempotency_key());
    }
    blocks.push(completed());
    for service in contract.services() {
        blocks.push(namespace(contract, service));
        blocks.push(client(contract, service, messages));
        for op in service.ops() {
            blocks.push(declared_error(service, op, messages));
            blocks.push(decoder(service, op, messages));
            blocks.push(call(service, op, messages));
        }
    }
    joined(&blocks)
}

/// The blocks of a generated file, one blank line between them and one newline at the end.
fn joined(blocks: &[Vec<String>]) -> String {
    let mut source = blocks
        .iter()
        .map(|block| block.join("\n"))
        .collect::<Vec<_>>()
        .join("\n\n");
    source.push('\n');
    source
}

fn header(contract: &Contract) -> Vec<String> {
    vec![
        format!(
            "// Generated by protoc-gen-ostrel from the contract `{}`. Do not edit.",
            contract.package()
        ),
        format!(
            "// Include it in a module of its own: `mod {} {{ include!({:?}); }}`.",
            names::snake(
                contract
                    .package()
                    .as_str()
                    .split('.')
                    .next()
                    .unwrap_or_default()
            ),
            stub_file(contract)
        ),
    ]
}

fn imports(contract: &Contract) -> Vec<String> {
    let identifiers = if targets_group(contract) {
        "use ostrel_sdk::identifiers::{GroupName, OpId, OpIdError};"
    } else {
        "use ostrel_sdk::identifiers::{OpId, OpIdError};"
    };
    vec![
        "use std::fmt;".to_owned(),
        "use std::future::{Future, IntoFuture};".to_owned(),
        "use std::pin::Pin;".to_owned(),
        String::new(),
        identifiers.to_owned(),
        "use ostrel_sdk::{".to_owned(),
        "    Call, CallError, CallTimeout, Client, Completion, DeclaredError, MetadataName, UserToken,"
            .to_owned(),
        "};".to_owned(),
        "use prost::Message as _;".to_owned(),
    ]
}

fn targets_group(contract: &Contract) -> bool {
    contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .any(Op::caller_targets_group)
}

fn content_hash(contract: &Contract) -> Vec<String> {
    vec![
        "/// The content hash of `DESCRIPTOR_SET`, which a responder registers this contract by."
            .to_owned(),
        format!(
            "pub const CONTENT_HASH: &str = {:?};",
            contract.descriptor_set().content_hash().as_str()
        ),
    ]
}

fn required_runtime() -> Vec<String> {
    vec![
        "/// The versions of `ostrel-sdk` that read the gateway protocol the way this stub expects."
            .to_owned(),
        format!("pub const REQUIRED_RUNTIME: &str = {REQUIRED_RUNTIME:?};"),
    ]
}

fn call_options(contract: &Contract) -> Vec<String> {
    let mut lines = vec![
        "/// What a caller tightens on a call of this contract before awaiting it.".to_owned(),
        "#[derive(Debug, Default)]".to_owned(),
        "struct CallOptions {".to_owned(),
        "    on_behalf_of: Option<UserToken>,".to_owned(),
        "    timeout: Option<CallTimeout>,".to_owned(),
    ];
    if targets_group(contract) {
        lines.push("    target_group: Option<GroupName>,".to_owned());
    }
    lines.extend([
        "    metadata: Vec<(MetadataName, String)>,".to_owned(),
        "}".to_owned(),
        String::new(),
        "impl CallOptions {".to_owned(),
        "    fn apply(self, call: Call) -> Call {".to_owned(),
        "        let mut call = call;".to_owned(),
        "        if let Some(user) = self.on_behalf_of {".to_owned(),
        "            call = call.on_behalf_of(user);".to_owned(),
        "        }".to_owned(),
        "        if let Some(timeout) = self.timeout {".to_owned(),
        "            call = call.timeout(timeout);".to_owned(),
        "        }".to_owned(),
    ]);
    if targets_group(contract) {
        lines.extend([
            "        if let Some(group) = self.target_group {".to_owned(),
            "            call = call.target_group(group);".to_owned(),
            "        }".to_owned(),
        ]);
    }
    lines.extend([
        "        for (name, value) in self.metadata {".to_owned(),
        "            call = call.metadata(name, value);".to_owned(),
        "        }".to_owned(),
        "        call".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn unreadable_result() -> Vec<String> {
    UNREADABLE_RESULT.lines().map(str::to_owned).collect()
}

fn missing_idempotency_key() -> Vec<String> {
    MISSING_IDEMPOTENCY_KEY.lines().map(str::to_owned).collect()
}

fn completed() -> Vec<String> {
    COMPLETED.lines().map(str::to_owned).collect()
}

fn namespace(contract: &Contract, service: &Service) -> Vec<String> {
    let mut lines = vec![
        format!(
            "/// The ops of the service `{}`, as a responder names the subset it serves.",
            qualified(contract, service)
        ),
        format!("pub struct {};", namespace_of(service)),
        String::new(),
        format!("impl {} {{", namespace_of(service)),
    ];
    lines.extend(service.ops().iter().map(|op| {
        format!(
            "    pub const {}: &str = {:?};",
            names::screaming_snake(op.method()),
            op.id().to_string()
        )
    }));
    lines.push("}".to_owned());
    lines
}

fn client(contract: &Contract, service: &Service, messages: &MessagesPath) -> Vec<String> {
    let client = client_of(service);
    let mut lines = vec![
        format!(
            "/// A caller's client of the service `{}`.",
            qualified(contract, service)
        ),
        "#[derive(Debug, Clone)]".to_owned(),
        format!("pub struct {client} {{"),
        "    ostrel: Client,".to_owned(),
    ];
    lines.extend(
        service
            .ops()
            .iter()
            .map(|op| format!("    {}: OpId,", method_of(op))),
    );
    lines.extend([
        "}".to_owned(),
        String::new(),
        format!("impl {client} {{"),
        "    /// # Errors".to_owned(),
        "    ///".to_owned(),
        "    /// Returns the error of the first op id that does not parse, which only a defect of"
            .to_owned(),
        "    /// `protoc-gen-ostrel` produces.".to_owned(),
        "    pub fn new(ostrel: &Client) -> Result<Self, OpIdError> {".to_owned(),
        "        Ok(Self {".to_owned(),
        "            ostrel: ostrel.clone(),".to_owned(),
    ]);
    lines.extend(service.ops().iter().map(|op| {
        format!(
            "            {}: {}::{}.parse()?,",
            method_of(op),
            namespace_of(service),
            names::screaming_snake(op.method())
        )
    }));
    lines.extend(["        })".to_owned(), "    }".to_owned()]);
    for op in service.ops() {
        lines.push(String::new());
        lines.extend(op_method(service, op, messages));
    }
    lines.push("}".to_owned());
    lines
}

fn op_method(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(key) = op.key_field() {
        lines.extend(["    /// # Errors".to_owned(), "    ///".to_owned()]);
        lines.extend(doc(
            4,
            &format!(
                "Returns `MissingIdempotencyKey` when `{}`, the op's idempotency key field, is empty.",
                key.path()
            ),
        ));
    }
    if op.is_deprecated() {
        lines.push(format!(
            "    #[deprecated(note = \"the contract deprecates `{}`\")]",
            op.id()
        ));
    }
    let answer = op.key_field().map_or_else(
        || call_of(service, op),
        |_| format!("Result<{}, MissingIdempotencyKey>", call_of(service, op)),
    );
    lines.extend(signature(
        &format!("    pub fn {}", method_of(op)),
        &[
            "&self".to_owned(),
            format!("request: {}", type_path(messages, op.request_type())),
        ],
        &answer,
    ));
    if let Some(key) = op.key_field() {
        lines.extend(key_check(service, op, key));
    }
    let answered = op.key_field().is_some();
    let open = if answered { "Ok(" } else { "" };
    let close = if answered { "})" } else { "}" };
    lines.extend([
        format!("        {open}{} {{", call_of(service, op)),
        "            ostrel: self.ostrel.clone(),".to_owned(),
        format!("            op: self.{}.clone(),", method_of(op)),
        "            request,".to_owned(),
        "            options: CallOptions::default(),".to_owned(),
        format!("        {close}"),
        "    }".to_owned(),
    ]);
    lines
}

/// A doc comment of `text`, wrapped at the width the emitter writes to.
fn doc(indent: usize, text: &str) -> Vec<String> {
    let pad = " ".repeat(indent);
    let prefix = format!("{pad}///");
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= WIDTH => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(format!("{prefix} {word}")),
        }
    }
    lines
}

/// The guard that refuses an empty idempotency key before the call is built.
fn key_check(service: &Service, op: &Op, key: &KeyField) -> Vec<String> {
    let mut lines = empty_key(key, 8);
    lines.extend([
        "            return Err(MissingIdempotencyKey {".to_owned(),
        format!(
            "                op: {}::{},",
            namespace_of(service),
            names::screaming_snake(op.method())
        ),
        format!("                field: {:?},", key.path()),
        "            });".to_owned(),
        "        }".to_owned(),
    ]);
    lines
}

/// The `if` whose condition holds when the key field is absent or empty.
fn empty_key(key: &KeyField, indent: usize) -> Vec<String> {
    let mut calls: Vec<String> = Vec::new();
    for (step, message) in key.messages().iter().enumerate() {
        let field = names::snake(message);
        match key.messages().get(step.wrapping_sub(1)) {
            None => calls.push(format!(".{field}")),
            Some(previous) => {
                let holder = names::snake(previous);
                calls.push(format!(".and_then(|{holder}| {holder}.{field}.as_ref())"));
            }
        }
        if step == 0 {
            calls.push(".as_ref()".to_owned());
        }
    }
    match key.messages().last() {
        None => calls.push(format!(".{}", empty_leaf(key.leaf()))),
        Some(holder) => {
            let holder = names::snake(holder);
            calls.push(format!(
                ".is_none_or(|{holder}| {holder}.{})",
                empty_leaf(key.leaf())
            ));
        }
    }
    wrapped_if("request", &calls, indent)
}

/// The test that is true when the key field of a message is absent or empty. A field with explicit
/// presence is read through its default, so no closure of the test is a bare method call, which the
/// lint profile of a stub's reader may refuse.
fn empty_leaf(leaf: &KeyFieldLeaf) -> String {
    let field = names::snake(leaf.name());
    match (leaf.kind(), leaf.has_explicit_presence()) {
        (ScalarKind::Text | ScalarKind::Bytes, false) => format!("{field}.is_empty()"),
        (ScalarKind::Integer, false) => format!("{field} == 0"),
        (ScalarKind::Text | ScalarKind::Bytes, true) => {
            format!("{field}.as_deref().unwrap_or_default().is_empty()")
        }
        (ScalarKind::Integer, true) => format!("{field}.unwrap_or_default() == 0"),
    }
}

/// `if receiver.call().call() {` on one line while it fits, and one call per line once it does not.
fn wrapped_if(receiver: &str, calls: &[String], indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    let one_line = format!("{pad}if {receiver}{} {{", calls.concat());
    if one_line.chars().count() <= WIDTH {
        return vec![one_line];
    }
    let mut lines = vec![format!("{pad}if {receiver}")];
    lines.extend(calls.iter().map(|call| format!("{pad}    {call}")));
    lines.push(format!("{pad}{{"));
    lines
}

/// `pub fn name(parameters) -> answer {` on one line while it fits, and one parameter per line once it
/// does not.
fn signature(header: &str, parameters: &[String], answer: &str) -> Vec<String> {
    let one_line = format!("{header}({}) -> {answer} {{", parameters.join(", "));
    if one_line.chars().count() <= WIDTH {
        return vec![one_line];
    }
    let indent = header.len() - header.trim_start().len();
    let pad = " ".repeat(indent);
    let mut lines = vec![format!("{header}(")];
    lines.extend(
        parameters
            .iter()
            .map(|parameter| format!("{pad}    {parameter},")),
    );
    lines.push(format!("{pad}) -> {answer} {{"));
    lines
}

fn declared_error(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let error = error_of(service, op);
    let mut lines = vec![
        format!("/// The errors `{}` declares.", op.id()),
        "#[derive(Debug)]".to_owned(),
        format!("pub enum {error} {{"),
    ];
    lines.extend(op.declared_errors().iter().map(|declared| {
        format!(
            "    {}({}),",
            variant_of(declared),
            type_path(messages, declared)
        )
    }));
    lines.extend([
        "    /// A result of the op this stub cannot read.".to_owned(),
        "    Unreadable(UnreadableResult),".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl fmt::Display for {error} {{"),
        "    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {".to_owned(),
        "        match self {".to_owned(),
    ]);
    for declared in op.declared_errors() {
        lines.extend([
            format!("            Self::{}(_) => {{", variant_of(declared)),
            format!(
                "                formatter.write_str(\"the op reported `{}`\")",
                declared.full_name()
            ),
            "            }".to_owned(),
        ]);
    }
    lines.extend([
        "            Self::Unreadable(unreadable) => unreadable.fmt(formatter),".to_owned(),
        "        }".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl std::error::Error for {error} {{"),
        "    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {".to_owned(),
        "        match self {".to_owned(),
    ]);
    if !op.declared_errors().is_empty() {
        lines.extend(wrapped_arm(
            &op.declared_errors()
                .iter()
                .map(|declared| format!("Self::{}(_)", variant_of(declared)))
                .collect::<Vec<_>>(),
            "None,",
        ));
    }
    lines.extend([
        "            Self::Unreadable(unreadable) => Some(unreadable),".to_owned(),
        "        }".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

/// `A | B => answer,` on one line while it fits, and one pattern per line once it does not.
fn wrapped_arm(patterns: &[String], answer: &str) -> Vec<String> {
    let one_line = format!("            {} => {answer}", patterns.join(" | "));
    if one_line.chars().count() <= WIDTH {
        return vec![one_line];
    }
    let mut lines = Vec::new();
    for (position, pattern) in patterns.iter().enumerate() {
        let separator = if position + 1 == patterns.len() {
            ""
        } else {
            " |"
        };
        lines.push(format!("            {pattern}{separator}"));
    }
    lines.push(format!("            => {answer}"));
    lines
}

fn decoder(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let error = error_of(service, op);
    let mut lines = vec![format!(
        "fn {}(error: &DeclaredError) -> Result<{error}, UnreadableResult> {{",
        decoder_of(service, op)
    )];
    if op.declared_errors().is_empty() {
        lines.extend([
            "    Err(UnreadableResult::UndeclaredError {".to_owned(),
            "        type_name: error.type_name().to_owned(),".to_owned(),
            "    })".to_owned(),
            "}".to_owned(),
        ]);
        return lines;
    }
    lines.push("    match error.type_name() {".to_owned());
    for declared in op.declared_errors() {
        lines.extend([
            format!("        {:?} => {{", declared.full_name()),
            format!(
                "            {}::decode(error.payload())",
                type_path(messages, declared)
            ),
            format!("                .map({error}::{})", variant_of(declared)),
            "                .map_err(|source| UnreadableResult::ErrorPayload {".to_owned(),
            "                    type_name: error.type_name().to_owned(),".to_owned(),
            "                    source,".to_owned(),
            "                })".to_owned(),
            "        }".to_owned(),
        ]);
    }
    lines.extend([
        "        type_name => Err(UnreadableResult::UndeclaredError {".to_owned(),
        "            type_name: type_name.to_owned(),".to_owned(),
        "        }),".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn call(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let call = call_of(service, op);
    let mut lines = vec![
        format!(
            "/// The call of `{}` a caller tightens before awaiting it.",
            op.id()
        ),
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {call} {{"),
        "    ostrel: Client,".to_owned(),
        "    op: OpId,".to_owned(),
        format!("    request: {},", type_path(messages, op.request_type())),
        "    options: CallOptions,".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl {call} {{"),
        "    /// The end user the call is made for.".to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn on_behalf_of(mut self, user: UserToken) -> Self {".to_owned(),
        "        self.options.on_behalf_of = Some(user);".to_owned(),
        "        self".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// How long the caller gives the call, which only tightens the op's own timeout."
            .to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn timeout(mut self, timeout: CallTimeout) -> Self {".to_owned(),
        "        self.options.timeout = Some(timeout);".to_owned(),
        "        self".to_owned(),
        "    }".to_owned(),
    ];
    if op.caller_targets_group() {
        lines.extend([
            String::new(),
            "    /// The group this `TARGETED` call goes to.".to_owned(),
            "    #[must_use]".to_owned(),
            "    pub fn target_group(mut self, group: GroupName) -> Self {".to_owned(),
            "        self.options.target_group = Some(group);".to_owned(),
            "        self".to_owned(),
            "    }".to_owned(),
        ]);
    }
    lines.extend([
        String::new(),
        "    /// One metadata entry the responder receives unchanged.".to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn metadata(mut self, name: MetadataName, value: String) -> Self {".to_owned(),
        "        self.options.metadata.push((name, value));".to_owned(),
        "        self".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl IntoFuture for {call} {{"),
        format!(
            "    type Output = Result<{}, CallError<{}>>;",
            type_path(messages, op.response_type()),
            error_of(service, op)
        ),
        "    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;".to_owned(),
        String::new(),
        "    fn into_future(self) -> Self::IntoFuture {".to_owned(),
        "        Box::pin(async move {".to_owned(),
        "            let call = Call::of(self.op, self.request.encode_to_vec())".to_owned(),
        format!(
            "                .request_type({:?}.to_owned());",
            op.request_type().full_name()
        ),
        "            completed(".to_owned(),
        "                self.ostrel.call(self.options.apply(call)).await,".to_owned(),
        format!("                {},", decoder_of(service, op)),
        format!("                {}::Unreadable,", error_of(service, op)),
        "            )".to_owned(),
        "        })".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn descriptor_source(contract: &Contract) -> String {
    let mut lines = vec![
        format!(
            "// Generated by protoc-gen-ostrel from the contract `{}`. Do not edit.",
            contract.package()
        ),
        format!("// {}", contract.descriptor_set().content_hash()),
        String::new(),
        format!(
            "/// The canonical descriptor set of the contract `{}` this stub was generated from, which",
            contract.package()
        ),
        "/// a responder registers with and a node compares to the revision it holds.".to_owned(),
        "pub const DESCRIPTOR_SET: &[u8] = b\"\\".to_owned(),
    ];
    let bytes = contract.descriptor_set().as_bytes();
    let chunks: Vec<&[u8]> = bytes.chunks(BYTES_PER_LINE).collect();
    for (position, chunk) in chunks.iter().enumerate() {
        let end = if position + 1 == chunks.len() {
            "\";"
        } else {
            "\\"
        };
        lines.push(format!("    {}{end}", Escaped(chunk)));
    }
    let mut source = lines.join("\n");
    source.push('\n');
    source
}

/// How many bytes of the descriptor set one line of the stub carries.
const BYTES_PER_LINE: usize = 16;

/// Bytes as the escapes of a Rust byte string, which is the only way a `protoc` plugin can carry them:
/// a response's file content is a protobuf string, so it is never arbitrary bytes.
struct Escaped<'b>(&'b [u8]);

impl std::fmt::Display for Escaped<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0
            .iter()
            .try_for_each(|byte| write!(formatter, "\\x{byte:02x}"))
    }
}

fn qualified(contract: &Contract, service: &Service) -> String {
    format!("{}.{}", contract.package(), service.name())
}

fn namespace_of(service: &Service) -> String {
    names::upper_camel(service.name())
}

fn client_of(service: &Service) -> String {
    format!("{}Client", namespace_of(service))
}

fn call_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Call",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

fn error_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Error",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

fn decoder_of(service: &Service, op: &Op) -> String {
    names::snake(&format!("{}_{}_error", service.name(), op.method()))
}

fn method_of(op: &Op) -> String {
    names::snake(op.method())
}

fn variant_of(declared: &MessageType) -> String {
    names::upper_camel(
        declared
            .nesting()
            .last()
            .map_or("", |innermost| innermost.as_str()),
    )
}

/// The variant of a declared error named by its full protobuf name.
fn variant_of_name(full_name: &str) -> String {
    names::upper_camel(full_name.rsplit('.').next().unwrap_or(full_name))
}

/// The Rust path of a message type, through the modules `prost-build` nests it in.
fn type_path(messages: &MessagesPath, message: &MessageType) -> String {
    let mut path = messages.as_str().to_owned();
    let holders = message.nesting().len().saturating_sub(1);
    for parent in message.nesting().iter().take(holders) {
        path.push_str("::");
        path.push_str(&names::snake(parent));
    }
    if let Some(name) = message.nesting().last() {
        path.push_str("::");
        path.push_str(&names::upper_camel(name));
    }
    path
}

const UNREADABLE_RESULT: &str = r#"/// A result an op answered with that this stub cannot read: the caller and the responder hold
/// different revisions of the contract, or a payload does not decode as the type it names.
#[derive(Debug)]
pub enum UnreadableResult {
    UndeclaredError {
        type_name: String,
    },
    ErrorPayload {
        type_name: String,
        source: prost::DecodeError,
    },
    Response {
        source: prost::DecodeError,
    },
}

impl fmt::Display for UnreadableResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UndeclaredError { type_name } => write!(
                formatter,
                "the responder reported `{type_name}`, which the op does not declare"
            ),
            Self::ErrorPayload { type_name, .. } => write!(
                formatter,
                "the error the responder reported is no `{type_name}`"
            ),
            Self::Response { .. } => {
                formatter.write_str("the response the responder sent does not decode")
            }
        }
    }
}

impl std::error::Error for UnreadableResult {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::UndeclaredError { .. } => None,
            Self::ErrorPayload { source, .. } | Self::Response { source } => Some(source),
        }
    }
}"#;

const MISSING_IDEMPOTENCY_KEY: &str = r#"/// Why a call was not prepared: the op's idempotency key
/// field is empty, and Ostrel would refuse the call for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingIdempotencyKey {
    op: &'static str,
    field: &'static str,
}

impl MissingIdempotencyKey {
    pub fn op(self) -> &'static str {
        self.op
    }

    /// The field path of the op's `idempotency.key_field`.
    pub fn field(self) -> &'static str {
        self.field
    }
}

impl fmt::Display for MissingIdempotencyKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the idempotency key field `{}` of `{}` is empty",
            self.field, self.op
        )
    }
}

impl std::error::Error for MissingIdempotencyKey {}"#;

const COMPLETED: &str = r"/// The op's response, the error it declares, or the outcome Ostrel ended the call with.
fn completed<R, E>(
    completion: Completion,
    declared: fn(&DeclaredError) -> Result<E, UnreadableResult>,
    unreadable: fn(UnreadableResult) -> E,
) -> Result<R, CallError<E>>
where
    R: prost::Message + Default,
{
    match completion {
        Completion::Response(payload) => R::decode(payload.as_slice())
            .map_err(|source| CallError::App(unreadable(UnreadableResult::Response { source }))),
        Completion::Declared(error) => {
            Err(CallError::App(declared(&error).unwrap_or_else(unreadable)))
        }
        Completion::Failed(failure) => Err(CallError::Ostrel(failure)),
    }
}";

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
