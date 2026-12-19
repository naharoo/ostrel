//! The Rust emitter: the stub a `lang=rust` invocation answers with.
//!
//! The stub is read by the people who call the contract, so it is written as they would write it: no
//! attribute silences a lint in it, no path it names can fail to parse at runtime, and nothing in it
//! panics. Every item is named after the service it belongs to, so two services of one contract that
//! share an op name never collide.

mod names;

use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use crate::contract::{Contract, KeyField, KeyFieldLeaf, MessageType, Op, ScalarKind, Service};
use crate::parameters::{MessagesPath, RustStubParameters};

use crate::generated::{GeneratedFile, REQUIRED_RUNTIME};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RustStubError {
    #[error("`{first}` and `{second}` both generate the Rust item `{name}`")]
    ClashingItems {
        name: String,
        first: String,
        second: String,
    },
    #[error(
        "`{element}` generates the Rust item `{name}`, which every stub of this plugin already uses"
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
    #[error(
        "`{op}` takes its key through `{field}`, a member of a oneof, which prost writes as a field of an enum that the stub cannot read it from"
    )]
    KeyInOneof { op: OpId, field: String },
}

/// The widest line the emitter writes before it wraps, as `rustfmt` counts it.
const WIDTH: usize = 100;

/// The method of a handler trait that turns an implementor into the handlers `Client::serve` runs, which no
/// op may be named like.
const HANDLERS_METHOD: &str = "handlers";

/// The members of a client that no op's method or field may be named like: the constructor and the field
/// that holds the runtime client.
const CLIENT_MEMBERS: [&str; 2] = ["new", "ostrel"];

/// The items of the standard library every stub imports, by the module they come from.
const STD_IMPORTS: [(&str, &[&str]); 4] = [
    ("std", &["fmt"]),
    ("std::future", &["Future", "IntoFuture"]),
    ("std::pin", &["Pin"]),
    ("std::sync", &["Arc"]),
];

/// The identifiers every stub imports; `GROUP_NAME` joins them in a stub that names a group.
const IDENTIFIER_IMPORTS: [&str; 1] = ["OpId"];

/// Reserved in every stub, so that a contract's name does not depend on whether one of its ops targets a
/// group.
const GROUP_NAME: &str = "GroupName";

/// The items of the SDK's root every stub imports.
const SDK_IMPORTS: [&str; 19] = [
    "Call",
    "CallError",
    "CallTimeout",
    "Client",
    "Completion",
    "Ctx",
    "DeclaredError",
    "DeclaredReply",
    "Failure",
    "Handled",
    "Handler",
    "HandlerError",
    "Handlers",
    "HandlersError",
    "Interruption",
    "MetadataName",
    "ProgressObserver",
    "ProgressReport",
    "UserToken",
];

/// The items of the SDK's root a stub imports only when one of its ops is a Broadcast, and reserves always.
const BROADCAST_IMPORTS: [&str; 3] = ["BranchResult", "BranchStream", "Collected"];

/// The items of the SDK's root a stub imports only when one of its ops is not a Broadcast, and reserves
/// always: the handle of a call that was started and the attachment to one that is running.
const UNICAST_IMPORTS: [&str; 5] = [
    "Attachment",
    "CallHandle",
    "CallSnapshot",
    "CancelError",
    "ProtocolViolation",
];

/// The items of the SDK's root a stub imports when it has a streaming op and no other that is not a
/// Broadcast: what a call that was accepted is cancelled with. They are among [`UNICAST_IMPORTS`].
const STREAM_IMPORTS: [&str; 2] = ["CallSnapshot", "CancelError"];

/// The items every stub declares besides those it generates per service.
const DECLARED_ITEMS: [&str; 8] = [
    "CONTENT_HASH",
    "REQUIRED_RUNTIME",
    "DESCRIPTOR_SET",
    "CallOptions",
    "interrupted",
    "missing_idempotency_key",
    "completed",
    "streamed",
];

/// The names of the prelude that a stub writes, which an item of the same name would shadow.
const PRELUDE_ITEMS: [&str; 12] = [
    "Option", "Result", "Vec", "Box", "String", "Send", "Sync", "Sized", "Default", "Ok", "Err",
    "Some",
];

/// Whether a stub already has an item of this name, so a generated item cannot take it.
fn is_reserved_item(name: &str) -> bool {
    STD_IMPORTS
        .iter()
        .flat_map(|(_, imported)| imported.iter())
        .chain(IDENTIFIER_IMPORTS.iter())
        .chain(std::iter::once(&GROUP_NAME))
        .chain(SDK_IMPORTS.iter())
        .chain(BROADCAST_IMPORTS.iter())
        .chain(UNICAST_IMPORTS.iter())
        .chain(DECLARED_ITEMS.iter())
        .chain(PRELUDE_ITEMS.iter())
        .any(|reserved| *reserved == name)
}

fn is_reserved_method(name: &str) -> bool {
    name == HANDLERS_METHOD || CLIENT_MEMBERS.contains(&name)
}

/// The stub of `contract` and the file carrying its canonical descriptor set.
pub fn generate(
    contract: &Contract,
    parameters: &RustStubParameters,
) -> Result<Vec<GeneratedFile>, RustStubError> {
    check_names(contract, parameters.messages_path())?;
    Ok(vec![
        GeneratedFile::new(
            stub_file(contract),
            stub_source(contract, parameters.messages_path()),
        ),
        GeneratedFile::new(descriptor_file(contract), descriptor_source(contract)),
    ])
}

/// The stub of `contract` with its canonical descriptor set in the same text, for a build script that
/// appends it to the module `prost` wrote for the package's messages.
#[cfg(feature = "prost-build")]
pub(crate) fn generate_inline(
    contract: &Contract,
    messages: &MessagesPath,
) -> Result<String, RustStubError> {
    check_names(contract, messages)?;
    Ok(stub_source_with(contract, messages, Placement::Inline))
}

fn stub_file(contract: &Contract) -> String {
    format!("{}.ostrel.rs", contract.package())
}

fn descriptor_file(contract: &Contract) -> String {
    format!("{}.ostrel.descriptor.rs", contract.package())
}

/// The modules the stub names in its paths and imports, which a module `prost` writes beside the stub's items
/// under the same name would hide or clash with.
const MODULES_THE_STUB_IMPORTS: [&str; 5] = ["std", "fmt", "prost", "ostrel_sdk", "core"];

/// Refuses a contract whose names the Rust mapping cannot keep apart, before a line is written. Where
/// the messages are in the module of the stub, the types of the contract are among the items it holds.
fn check_names(contract: &Contract, messages: &MessagesPath) -> Result<(), RustStubError> {
    let mut items: Vec<(String, String)> = Vec::new();
    if messages.is_this_module() {
        for source in contract.sources() {
            for name in source.top_level_types() {
                let element = format!("{}.{name}", contract.package());
                claim(&mut items, names::upper_camel(name), element)?;
            }
            for name in source.messages_with_a_nested_module() {
                let module = names::snake(name);
                if MODULES_THE_STUB_IMPORTS.contains(&module.as_str()) {
                    return Err(RustStubError::ReservedItem {
                        name: module,
                        element: format!("{}.{name}", contract.package()),
                    });
                }
            }
        }
    }
    for service in contract.services() {
        let element = format!("{}.{}", contract.package(), service.name());
        for name in [
            namespace_of(service),
            client_of(service),
            handler_of(service),
        ] {
            claim(&mut items, name, element.clone())?;
        }
        for op in service.ops() {
            let element = op.id().to_string();
            let method = method_of(op);
            if let Some(key) = op.key_field() {
                let in_oneof = key
                    .messages()
                    .iter()
                    .zip(key.places())
                    .map(|(message, place)| (message, place.oneof()))
                    .chain([(&key.leaf().name().to_owned(), key.leaf().oneof())])
                    .find_map(|(field, oneof)| oneof.map(|_| field.clone()));
                if let Some(field) = in_oneof {
                    return Err(RustStubError::KeyInOneof {
                        op: op.id().clone(),
                        field,
                    });
                }
            }
            if is_reserved_method(&method) {
                return Err(RustStubError::ReservedItem {
                    name: method,
                    element,
                });
            }
            for name in [
                call_of(service, op),
                error_of(service, op),
                decoder_of(service, op),
                dispatcher_of(service, op),
                replier_of(service, op),
            ] {
                claim(&mut items, name, element.clone())?;
            }
            if is_unary(op) {
                for name in [handle_of(service, op), attachment_of(service, op)] {
                    claim(&mut items, name, element.clone())?;
                }
            }
            for name in stream_items_of(service, op) {
                claim(&mut items, name, element.clone())?;
            }
            if op.is_broadcast() {
                for name in [
                    branches_of(service, op),
                    branch_of(service, op),
                    collected_of(service, op),
                ] {
                    claim(&mut items, name, element.clone())?;
                }
            }
            check_declared_errors(op)?;
        }
        claim_client_methods(service)?;
    }
    Ok(())
}

fn claim(
    items: &mut Vec<(String, String)>,
    name: String,
    element: String,
) -> Result<(), RustStubError> {
    if is_reserved_item(&name) {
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

/// The methods of a client: one per op, and for an op that is not a Broadcast the one that attaches to it.
fn claim_client_methods(service: &Service) -> Result<(), RustStubError> {
    let mut methods: Vec<(String, String)> = Vec::new();
    for op in service.ops() {
        let element = op.id().to_string();
        claim_method(&mut methods, method_of(op), &element)?;
        if is_unary(op) {
            claim_method(&mut methods, attach_method_of(op), &element)?;
        }
    }
    Ok(())
}

fn claim_method(
    methods: &mut Vec<(String, String)>,
    name: String,
    element: &str,
) -> Result<(), RustStubError> {
    if let Some((_, first)) = methods.iter().find(|(taken, _)| *taken == name) {
        return Err(RustStubError::ClashingItems {
            name,
            first: first.clone(),
            second: element.to_owned(),
        });
    }
    methods.push((name, element.to_owned()));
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
    stub_source_with(contract, messages, Placement::OwnFile)
}

/// Whether the stub is a file of its own, which includes the descriptor set's file, or text appended to a
/// module that holds the messages, which carries the set itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    OwnFile,
    #[cfg(feature = "prost-build")]
    Inline,
}

fn stub_source_with(contract: &Contract, messages: &MessagesPath, placement: Placement) -> String {
    let descriptor = match placement {
        Placement::OwnFile => vec![format!("include!({:?});", descriptor_file(contract))],
        #[cfg(feature = "prost-build")]
        Placement::Inline => descriptor_body(contract),
    };
    let mut blocks = vec![
        header(contract, placement),
        descriptor,
        imports(contract),
        content_hash(contract),
        required_runtime(),
        call_options(contract),
        interrupted(),
    ];
    if contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .any(|op| checked_key_field(op).is_some())
    {
        blocks.push(missing_idempotency_key());
    }
    blocks.push(completed());
    if has_streaming_op(contract) {
        blocks.push(streamed());
    }
    for service in contract.services() {
        blocks.push(namespace(contract, service));
        blocks.push(client(contract, service, messages));
        blocks.push(handler(contract, service, messages));
        for op in service.ops() {
            blocks.push(declared_error(service, op, messages));
            blocks.push(decoder(service, op, messages));
            if op.is_streaming() {
                blocks.push(stream_call(contract, service, op, messages));
                blocks.extend(stream_items(service, op, messages));
            } else {
                blocks.push(call(contract, service, op, messages));
                if op.is_broadcast() {
                    blocks.extend(broadcast_items(service, op, messages));
                } else {
                    blocks.extend(handle_items(service, op, messages));
                }
            }
            blocks.push(reply(service, op));
            blocks.push(if op.is_streaming() {
                stream_dispatch(service, op, messages)
            } else {
                dispatch(service, op, messages)
            });
        }
    }
    joined(&blocks)
}

/// The key field of an op that a request can leave empty, which is the only key field a stub checks.
fn checked_key_field(op: &Op) -> Option<&KeyField> {
    op.key_field().filter(|key| key.can_be_empty())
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

fn header(contract: &Contract, placement: Placement) -> Vec<String> {
    let mut lines = vec![format!(
        "// Generated by protoc-gen-ostrel from the contract `{}`. Do not edit.",
        contract.package()
    )];
    if placement == Placement::OwnFile {
        lines.push(format!(
            "// Include it in a module of its own: `mod {} {{ include!({:?}); }}`.",
            contract.package().as_str().replace('.', "_"),
            stub_file(contract)
        ));
    }
    lines
}

fn imports(contract: &Contract) -> Vec<String> {
    let mut lines: Vec<String> = STD_IMPORTS
        .iter()
        .flat_map(|(module, names)| {
            let names: Vec<&str> = names
                .iter()
                .copied()
                .filter(|name| *name != "IntoFuture" || has_future_call(contract))
                .collect();
            use_lines(module, &names)
        })
        .collect();
    lines.push(String::new());
    let mut identifiers = IDENTIFIER_IMPORTS.to_vec();
    if targets_group(contract) {
        identifiers.insert(0, GROUP_NAME);
    }
    lines.extend(use_lines("ostrel_sdk::identifiers", &identifiers));
    let mut sdk = SDK_IMPORTS.to_vec();
    if has_broadcast_op(contract) {
        sdk.extend(BROADCAST_IMPORTS);
    }
    if has_unary_op(contract) {
        sdk.extend(UNICAST_IMPORTS);
    } else if has_streaming_op(contract) {
        sdk.extend(STREAM_IMPORTS);
    }
    sdk.sort_unstable();
    lines.extend(use_lines("ostrel_sdk", &sdk));
    lines.push("use prost::Message as _;".to_owned());
    lines
}

/// `use module::{a, b};` on one line while it fits, and as many names per line as fit once it does not.
fn use_lines(module: &str, names: &[&str]) -> Vec<String> {
    let one_line = match names {
        [only] => format!("use {module}::{only};"),
        _ => format!("use {module}::{{{}}};", names.join(", ")),
    };
    if one_line.chars().count() <= WIDTH {
        return vec![one_line];
    }
    let mut lines = vec![format!("use {module}::{{")];
    let mut current = String::new();
    for name in names {
        let extended = if current.is_empty() {
            format!("{name},")
        } else {
            format!("{current} {name},")
        };
        if !current.is_empty() && USE_INDENT + extended.chars().count() > WIDTH {
            lines.push(format!("{}{current}", " ".repeat(USE_INDENT)));
            current = format!("{name},");
        } else {
            current = extended;
        }
    }
    lines.push(format!("{}{current}", " ".repeat(USE_INDENT)));
    lines.push("};".to_owned());
    lines
}

const USE_INDENT: usize = 4;

fn has_broadcast_op(contract: &Contract) -> bool {
    contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .any(Op::is_broadcast)
}

/// Whether a call of the contract is awaited for its response, or for the stream of a request-stream.
fn has_future_call(contract: &Contract) -> bool {
    contract.services().iter().flat_map(Service::ops).any(|op| {
        !op.is_broadcast() && matches!(pattern_of(op), Pattern::Other | Pattern::RequestStream)
    })
}

/// Whether an op is a request-response that is not a Broadcast: the only kind that is started, attached to
/// and reports progress.
fn is_unary(op: &Op) -> bool {
    !op.is_broadcast() && !op.is_streaming()
}

fn has_unary_op(contract: &Contract) -> bool {
    contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .any(is_unary)
}

fn has_streaming_op(contract: &Contract) -> bool {
    contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .any(Op::is_streaming)
}

/// How a call of an op is made and what it answers, as far as the stub's text is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pattern {
    /// Awaited for a response: a request-response.
    Other,
    RequestStream,
    StreamRequest,
    Channel,
}

fn pattern_of(op: &Op) -> Pattern {
    match op.exchange_pattern() {
        ExchangePattern::RequestStream => Pattern::RequestStream,
        ExchangePattern::StreamRequest => Pattern::StreamRequest,
        ExchangePattern::Channel => Pattern::Channel,
        ExchangePattern::RequestResponse | ExchangePattern::Unspecified => Pattern::Other,
    }
}

fn targets_group(contract: &Contract) -> bool {
    contract
        .services()
        .iter()
        .flat_map(Service::ops)
        .any(Op::caller_targets_group)
}

/// The method call that says which descriptor set a call was compiled from.
fn compiled_from(contract: &Contract) -> String {
    format!(
        ".compiled_from(ostrel_sdk::content_hash!({:?}))",
        contract.descriptor_set().content_hash().as_str()
    )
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
        String::new(),
        "const _: () = ostrel_sdk::require_runtime(REQUIRED_RUNTIME);".to_owned(),
    ]
}

fn call_options(contract: &Contract) -> Vec<String> {
    let mut lines = vec![
        "/// What a caller tightens on a call of this contract before awaiting it.".to_owned(),
        "#[derive(Debug, Default)]".to_owned(),
        "struct CallOptions {".to_owned(),
        "    on_behalf_of: Option<String>,".to_owned(),
        "    timeout: Option<std::time::Duration>,".to_owned(),
    ];
    if targets_group(contract) {
        lines.push("    target_group: Option<GroupName>,".to_owned());
    }
    lines.extend([
        "    idempotency_key: Option<String>,".to_owned(),
        "    metadata: Vec<(String, String)>,".to_owned(),
        "}".to_owned(),
        String::new(),
        "impl CallOptions {".to_owned(),
        "    fn apply(self, call: Call) -> Result<Call, Interruption> {".to_owned(),
        "        let mut call = call;".to_owned(),
        "        if let Some(key) = self.idempotency_key {".to_owned(),
        "            call = call.idempotency_key(key);".to_owned(),
        "        }".to_owned(),
        "        if let Some(user) = self.on_behalf_of {".to_owned(),
        "            let user = user.parse::<UserToken>().map_err(|error| Interruption::InvalidRequest {".to_owned(),
        "                detail: format!(\"the user token of the call is not valid: {error}\"),".to_owned(),
        "            })?;".to_owned(),
        "            call = call.on_behalf_of(user);".to_owned(),
        "        }".to_owned(),
        "        if let Some(timeout) = self.timeout {".to_owned(),
        "            let timeout = CallTimeout::try_from(timeout).map_err(|error| Interruption::InvalidRequest {".to_owned(),
        "                detail: format!(\"the timeout of the call is not valid: {error}\"),".to_owned(),
        "            })?;".to_owned(),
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
        "            let name = name.parse::<MetadataName>().map_err(|error| Interruption::InvalidRequest {".to_owned(),
        "                detail: format!(\"the metadata name of the call is not valid: {error}\"),".to_owned(),
        "            })?;".to_owned(),
        "            call = call.metadata(name, value);".to_owned(),
        "        }".to_owned(),
        "        Ok(call)".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn interrupted() -> Vec<String> {
    INTERRUPTED.lines().map(str::to_owned).collect()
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
        "    pub fn new(ostrel: &Client) -> Self {".to_owned(),
        "        Self {".to_owned(),
        "            ostrel: ostrel.clone(),".to_owned(),
    ]);
    lines.extend(service.ops().iter().map(|op| {
        format!(
            "            {}: ostrel_sdk::op_id!({:?}),",
            method_of(op),
            op.id().to_string()
        )
    }));
    lines.extend(["        }".to_owned(), "    }".to_owned()]);
    for op in service.ops() {
        lines.push(String::new());
        lines.extend(op_method(service, op, messages));
        if is_unary(op) {
            lines.push(String::new());
            lines.extend(attach_method(service, op));
        }
    }
    lines.push("}".to_owned());
    lines
}

/// The client method that joins a call of the op that is already running, typed as the op's own calls are.
fn attach_method(service: &Service, op: &Op) -> Vec<String> {
    let attachment = attachment_of(service, op);
    let handle = handle_of(service, op);
    let mut lines = doc(
        4,
        &format!(
            "Joins the call of `{}` that another stream or another process started, or reads how it ended.",
            op.id()
        ),
    );
    lines.extend(signature(
        &format!("    pub async fn {}", attach_method_of(op)),
        &[
            "&self".to_owned(),
            "call_id: ostrel_sdk::identifiers::CallId".to_owned(),
        ],
        &format!("Result<{attachment}, CallError<{}>>", error_of(service, op)),
    ));
    lines.extend([
        format!(
            "        match self.ostrel.attach_expecting(&self.{}, call_id, None).await {{",
            method_of(op)
        ),
        format!(
            "            Ok(Attachment::Running(handle)) => Ok({attachment}::Running({handle} {{"
        ),
        "                inner: handle,".to_owned(),
        "                progress: ProgressObserver::default(),".to_owned(),
        "            })),".to_owned(),
        format!("            Ok(Attachment::Ended(completion)) => Ok({attachment}::Ended("),
        format!(
            "                completed(completion, {}),",
            decoder_of(service, op)
        ),
        "            )),".to_owned(),
        "            Err(failure) => Err(CallError::Ostrel(failure)),".to_owned(),
        "        }".to_owned(),
        "    }".to_owned(),
    ]);
    lines
}

/// The trait a responder implements for one service, and the method that turns its implementor into the
/// handlers of the service's ops.
fn handler(contract: &Contract, service: &Service, messages: &MessagesPath) -> Vec<String> {
    let mut lines = doc(
        0,
        &format!(
            "The handler of the service `{}`: one method per op, each given what the node told the \
             responder of the call and answering with the response of the op or an error it declares.",
            qualified(contract, service)
        ),
    );
    lines.push(format!(
        "pub trait {}: Send + Sync + 'static {{",
        handler_of(service)
    ));
    for op in service.ops() {
        lines.extend(handler_method(service, op, messages));
        lines.push(String::new());
    }
    lines.extend([
        "    /// The handlers of every op of the service, which `Client::serve` runs.".to_owned(),
        format!("    fn {HANDLERS_METHOD}(self) -> Result<Handlers, HandlersError>"),
        "    where".to_owned(),
        "        Self: Sized,".to_owned(),
        "    {".to_owned(),
        "        let handler = Arc::new(self);".to_owned(),
        "        Handlers::for_contract(".to_owned(),
        "            DESCRIPTOR_SET,".to_owned(),
        format!(
            "            ostrel_sdk::content_hash!({:?}),",
            contract.descriptor_set().content_hash().as_str()
        ),
        "            vec![".to_owned(),
    ]);
    for op in service.ops() {
        lines.extend(handler_entry(service, op));
    }
    lines.extend([
        "            ],".to_owned(),
        "        )".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn op_method(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let mut lines = Vec::new();
    if op.is_deprecated() {
        lines.push(format!(
            "    #[deprecated(note = \"the contract deprecates `{}`\")]",
            op.id()
        ));
    }
    let carries_request = matches!(pattern_of(op), Pattern::Other | Pattern::RequestStream);
    let mut parameters = vec!["&self".to_owned()];
    if carries_request {
        parameters.push(format!(
            "request: {}",
            type_path(messages, op.request_type())
        ));
    }
    lines.extend(signature(
        &format!("    pub fn {}", method_of(op)),
        &parameters,
        &call_of(service, op),
    ));
    lines.extend([
        format!("        {} {{", call_of(service, op)),
        "            ostrel: self.ostrel.clone(),".to_owned(),
        format!("            op: self.{}.clone(),", method_of(op)),
    ]);
    lines.push(if carries_request {
        "            request,".to_owned()
    } else {
        "            first: None,".to_owned()
    });
    lines.push("            options: CallOptions::default(),".to_owned());
    if !op.is_streaming() {
        lines.push("            progress: ProgressObserver::default(),".to_owned());
    }
    lines.extend(["        }".to_owned(), "    }".to_owned()]);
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

/// The guard that answers an empty idempotency key before anything is sent.
fn key_check(service: &Service, op: &Op, key: &KeyField, indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    let mut lines = empty_key(key, indent);
    lines.extend([
        format!(
            "{pad}    return Err(missing_idempotency_key({}::{}, {:?}));",
            namespace_of(service),
            names::screaming_snake(op.method()),
            key.path()
        ),
        format!("{pad}}}"),
    ]);
    lines
}

/// The `if` whose condition holds when the key field is absent or empty.
fn empty_key(key: &KeyField, indent: usize) -> Vec<String> {
    let leaf_test = empty_leaf(key.leaf());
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
        if step == 0 && (leaf_test.is_some() || key.messages().len() > 1) {
            calls.push(".as_ref()".to_owned());
        }
    }
    match (key.messages().last(), leaf_test) {
        (None, Some(test)) => calls.push(format!(".{test}")),
        (Some(holder), Some(test)) => {
            let holder = names::snake(holder);
            calls.push(format!(".is_none_or(|{holder}| {holder}.{test})"));
        }
        (Some(_), None) => calls.push(".is_none()".to_owned()),
        (None, None) => {}
    }
    wrapped_if("self.request", &calls, indent)
}

/// The test that is true when the key field of a message is empty, and none for a field no value of
/// which is empty: every integer is a key, 0 included, so only an absent optional integer is empty. A
/// field with explicit presence is read through its default, so no closure of the test is a bare method
/// call, which the lint profile of a stub's reader may refuse.
fn empty_leaf(leaf: &KeyFieldLeaf) -> Option<String> {
    let field = names::snake(leaf.name());
    match (leaf.kind(), leaf.has_explicit_presence()) {
        (ScalarKind::Text | ScalarKind::Bytes, false) => Some(format!("{field}.is_empty()")),
        (ScalarKind::Integer, false) => None,
        (ScalarKind::Text | ScalarKind::Bytes, true) => {
            Some(format!("{field}.as_deref().unwrap_or_default().is_empty()"))
        }
        (ScalarKind::Integer, true) => Some(format!("{field}.is_none()")),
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

/// The methods that turn a declared error into the error a handler returns.
fn handler_error_methods(error: &str) -> Vec<String> {
    vec![
        String::new(),
        format!("impl {error} {{"),
        "    /// Marks the error as one the handler vouches the call may try again after."
            .to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn retryable(self) -> HandlerError<Self> {".to_owned(),
        "        HandlerError::from(self).retryable()".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// A human-readable message the caller can read, which the node sanitizes first."
            .to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn with_message(self, message: String) -> HandlerError<Self> {".to_owned(),
        "        HandlerError::from(self).with_message(message)".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]
}

fn declared_error(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let error = error_of(service, op);
    let mut lines = vec![
        format!("/// The errors `{}` declares.", op.id()),
        "#[derive(Debug)]".to_owned(),
    ];
    if op.declared_errors().is_empty() {
        lines.push(format!("pub enum {error} {{}}"));
    } else {
        lines.push(format!("pub enum {error} {{"));
        lines.extend(op.declared_errors().iter().map(|declared| {
            format!(
                "    {}({}),",
                variant_of(declared),
                type_path(messages, declared)
            )
        }));
        lines.push("}".to_owned());
    }
    lines.extend(handler_error_methods(&error));
    lines.extend([String::new(), format!("impl fmt::Display for {error} {{")]);
    if op.declared_errors().is_empty() {
        lines.extend([
            "    fn fmt(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {".to_owned(),
            "        match *self {}".to_owned(),
        ]);
    } else {
        lines.extend([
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
        lines.push("        }".to_owned());
    }
    lines.extend([
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl From<{error}> for HandlerError<{error}> {{"),
        format!("    fn from(error: {error}) -> Self {{"),
        "        HandlerError::declared(error)".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn decoder(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let error = error_of(service, op);
    let mut lines = vec![format!(
        "fn {}(error: &DeclaredError) -> Result<{error}, Interruption> {{",
        decoder_of(service, op)
    )];
    if op.declared_errors().is_empty() {
        lines.extend([
            "    Err(Interruption::UndeclaredError {".to_owned(),
            "        type_name: error.type_name().to_owned(),".to_owned(),
            "        executed: error.executed(),".to_owned(),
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
            "                .map_err(|source| Interruption::UnreadableResponse {".to_owned(),
            "                    reason: format!(".to_owned(),
            format!(
                "                        \"the error `{}` does not decode: {{source}}\"",
                declared.full_name()
            ),
            "                    ),".to_owned(),
            "                    executed: error.executed(),".to_owned(),
            "                })".to_owned(),
            "        }".to_owned(),
        ]);
    }
    lines.extend([
        "        type_name => Err(Interruption::UndeclaredError {".to_owned(),
        "            type_name: type_name.to_owned(),".to_owned(),
        "            executed: error.executed(),".to_owned(),
        "        }),".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

/// The method that gives the call of a header-key op its idempotency key.
fn key_setter() -> Vec<String> {
    vec![
        String::new(),
        "    /// The idempotency key of the call, which the op reads from the call's header."
            .to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn idempotency_key(mut self, key: String) -> Self {".to_owned(),
        "        self.options.idempotency_key = Some(key);".to_owned(),
        "        self".to_owned(),
        "    }".to_owned(),
    ]
}

/// What the stub tells the sdk about the key of a call before it is made, so the sdk knows whether the node
/// can recognise a second submission of it, and whether a second execution is the op's contract: only an
/// `AT_LEAST_ONCE` op's call is marked, as the sdk submits only a marked call again.
fn key_marking(op: &Op) -> &'static str {
    if !op.delivers_at_least_once() {
        ""
    } else if op.requires_a_generated_key_in_header() {
        ".generating_a_missing_key()"
    } else if op.key_field().is_some() {
        ".keyed_by_its_request()"
    } else {
        ""
    }
}

fn call(contract: &Contract, service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let call = call_of(service, op);
    let mut lines = vec![format!(
        "/// The call of `{}` a caller tightens before awaiting it.",
        op.id()
    )];
    if let Some(key) = checked_key_field(op) {
        lines.push("///".to_owned());
        lines.extend(doc(
            0,
            &format!(
                "Awaiting it sends nothing and answers `REJECTED/INVALID_ARGUMENT`, executed `NO`, \
                 when `{}`, the op's idempotency key field, is empty.",
                key.path()
            ),
        ));
    }
    lines.extend([
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {call} {{"),
        "    ostrel: Client,".to_owned(),
        "    op: OpId,".to_owned(),
        format!("    request: {},", type_path(messages, op.request_type())),
        "    options: CallOptions,".to_owned(),
        "    progress: ProgressObserver,".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl {call} {{"),
        "    /// The end user the call is made for.".to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn on_behalf_of(mut self, user: &str) -> Self {".to_owned(),
        "        self.options.on_behalf_of = Some(user.to_owned());".to_owned(),
        "        self".to_owned(),
        "    }".to_owned(),
    ]);
    lines.extend(call_builders(op));
    if op.is_broadcast() {
        lines.extend(broadcast_methods(contract, service, op));
        lines.push("}".to_owned());
        return lines;
    }
    lines.extend(prepared_method(contract, service, op));
    lines.extend(start_method(service, op));
    lines.extend([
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
        "            let (ostrel, call, mut progress) = self.prepared()?;".to_owned(),
        "            completed(".to_owned(),
        "                ostrel.call_reporting(call, progress.observer()).await,".to_owned(),
        format!("                {},", decoder_of(service, op)),
        "            )".to_owned(),
        "        })".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

/// The step every way of sending a unicast call shares: the call the caller described, or why it cannot be sent.
fn prepared_method(contract: &Contract, service: &Service, op: &Op) -> Vec<String> {
    let mut lines = vec![String::new()];
    lines.extend(signature(
        "    fn prepared",
        &["self".to_owned()],
        &format!(
            "Result<(Client, Call, ProgressObserver), CallError<{}>>",
            error_of(service, op)
        ),
    ));
    if let Some(key) = checked_key_field(op) {
        lines.extend(key_check(service, op, key, 8));
    }
    lines.extend([
        "        let call = Call::of(self.op, self.request.encode_to_vec())".to_owned(),
        format!(
            "            .request_type({:?}.to_owned())",
            op.request_type().full_name()
        ),
        format!("            {};", compiled_from(contract)),
        "        let call = match self.options.apply(call) {".to_owned(),
        format!("            Ok(call) => call{},", key_marking(op)),
        "            Err(interruption) => return Err(interrupted(interruption)),".to_owned(),
        "        };".to_owned(),
        "        Ok((self.ostrel, call, self.progress))".to_owned(),
        "    }".to_owned(),
    ]);
    lines
}

/// The method of a unicast call that submits it and hands over the handle of the accepted call.
fn start_method(service: &Service, op: &Op) -> Vec<String> {
    let handle = handle_of(service, op);
    let mut lines = vec![String::new()];
    lines.extend(doc(
        4,
        "Submits the call and answers once Ostrel accepted it, with the handle that waits for how it ends.",
    ));
    lines.extend(signature(
        "    pub async fn start",
        &["self".to_owned()],
        &format!("Result<{handle}, CallError<{}>>", error_of(service, op)),
    ));
    lines.extend([
        "        let (ostrel, call, progress) = self.prepared()?;".to_owned(),
        "        match ostrel.start(call).await {".to_owned(),
        format!(
            "            Ok(Attachment::Running(inner)) => Ok({handle} {{ inner, progress }}),"
        ),
        "            Ok(Attachment::Ended(Completion::Failed(failure))) => {".to_owned(),
        "                Err(CallError::Ostrel(failure))".to_owned(),
        "            }".to_owned(),
        "            Ok(Attachment::Ended(_decided)) => Err(interrupted(Interruption::Protocol("
            .to_owned(),
        "                ProtocolViolation::CompletedBeforeAccepted,".to_owned(),
        "            ))),".to_owned(),
        "            Err(failure) => Err(CallError::Ostrel(failure)),".to_owned(),
        "        }".to_owned(),
        "    }".to_owned(),
    ]);
    lines
}

/// The handle of a started call, and the attachment that joins one: both read the call's end as the op's
/// response or the error it declares.
fn handle_items(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<Vec<String>> {
    let handle = handle_of(service, op);
    let attachment = attachment_of(service, op);
    let error = error_of(service, op);
    let response = type_path(messages, op.response_type());
    let ended = format!("Result<{response}, CallError<{error}>>");
    let mut handle_lines = doc(
        0,
        &format!(
            "A call of `{}` that Ostrel accepted: it waits for how the call ends, asks for it to stop, or stops waiting.",
            op.id()
        ),
    );
    handle_lines.extend([
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {handle} {{"),
        "    inner: CallHandle,".to_owned(),
        "    progress: ProgressObserver,".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl {handle} {{"),
        "    /// The call a re-attach names and a cancel selects.".to_owned(),
        "    pub fn call_id(&self) -> ostrel_sdk::identifiers::CallId {".to_owned(),
        "        self.inner.call_id()".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// When the call ends whatever happens.".to_owned(),
        "    pub fn deadline(&self) -> std::time::SystemTime {".to_owned(),
        "        self.inner.deadline()".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// How the call ended: its response, the error it declares, or the outcome Ostrel ended it with."
            .to_owned(),
    ]);
    handle_lines.extend(signature(
        "    pub async fn result",
        &["mut self".to_owned()],
        &ended,
    ));
    handle_lines.extend([
        "        completed(".to_owned(),
        "            self.inner.result_reporting(self.progress.observer()).await,".to_owned(),
        format!("            {},", decoder_of(service, op)),
        "        )".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// Asks Ostrel to stop the call, for every party waiting on it. A reason longer than the gateway keeps"
            .to_owned(),
        "    /// is refused and nothing is sent.".to_owned(),
        "    pub async fn cancel(&self, reason: &str) -> Result<CallSnapshot, CancelError> {".to_owned(),
        "        self.inner.cancel_because(reason).await".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// Stops waiting for the call without affecting it: it keeps running.".to_owned(),
        "    pub async fn detach(self) {".to_owned(),
        "        self.inner.detach().await;".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    let mut attachment_lines = doc(
        0,
        &format!(
            "What a caller that joined a call of `{}` holds: the handle of the running call, or how it had already ended.",
            op.id()
        ),
    );
    attachment_lines.extend([
        "#[derive(Debug)]".to_owned(),
        format!("pub enum {attachment} {{"),
        format!("    Running({handle}),"),
        format!("    Ended({ended}),"),
        "}".to_owned(),
    ]);
    vec![handle_lines, attachment_lines]
}

/// The methods of a call that tighten it, beside the one that has it hand its reports on.
fn call_builders(op: &Op) -> Vec<String> {
    let mut lines = vec![
        String::new(),
        "    /// How long the caller gives the call, which only tightens the op's own timeout."
            .to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn timeout(mut self, timeout: std::time::Duration) -> Self {".to_owned(),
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
    if op.takes_key_from_header() {
        lines.extend(key_setter());
    }
    lines.extend([
        String::new(),
        "    /// One metadata entry the responder receives unchanged.".to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn metadata(mut self, name: &str, value: &str) -> Self {".to_owned(),
        "        self.options.metadata.push((name.to_owned(), value.to_owned()));".to_owned(),
        "        self".to_owned(),
        "    }".to_owned(),
    ]);
    if op.is_streaming() {
        return lines;
    }
    lines.extend([
        String::new(),
        "    /// Hands every report the call's responder makes while the call is waited on to `observe`."
            .to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn on_progress(".to_owned(),
        "        mut self,".to_owned(),
        "        observe: impl FnMut(ProgressReport) + Send + 'static,".to_owned(),
        "    ) -> Self {".to_owned(),
        "        self.progress = ProgressObserver::new(observe);".to_owned(),
        "        self".to_owned(),
        "    }".to_owned(),
    ]);
    lines
}

/// The methods of the call of a Broadcast op that start it: one that hands over its branches as they end,
/// and one that waits for the call to be decided.
fn broadcast_methods(contract: &Contract, service: &Service, op: &Op) -> Vec<String> {
    let error = error_of(service, op);
    let branches = branches_of(service, op);
    let collected = collected_of(service, op);
    let failed = collect_failed_of(service, op);
    let mut lines = vec![
        String::new(),
        "    /// Submits the call and answers once Ostrel accepted it, with the branches as they end."
            .to_owned(),
    ];
    lines.extend(signature(
        "    pub async fn branches",
        &["self".to_owned()],
        &format!("Result<{branches}, CallError<{error}>>"),
    ));
    if let Some(key) = checked_key_field(op) {
        lines.extend(key_check(service, op, key, 8));
    }
    lines.extend([
        "        let call = Call::of(self.op, self.request.encode_to_vec())".to_owned(),
        format!(
            "            .request_type({:?}.to_owned())",
            op.request_type().full_name()
        ),
        format!("            {};", compiled_from(contract)),
        "        let call = match self.options.apply(call) {".to_owned(),
        format!("            Ok(call) => call{},", key_marking(op)),
        "            Err(interruption) => return Err(interrupted(interruption)),".to_owned(),
        "        };".to_owned(),
        "        match self.ostrel.start_broadcast(call).await {".to_owned(),
        format!("            Ok(handle) => Ok({branches} {{"),
        "                stream: handle.into_stream(self.progress),".to_owned(),
        "            }),".to_owned(),
        "            Err(failure) => Err(CallError::Ostrel(failure)),".to_owned(),
        "        }".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// Submits the call and waits for it to be decided: its response with every branch, or its error with"
            .to_owned(),
        "    /// the branches received."
            .to_owned(),
        format!("    pub async fn collect(self) -> Result<{collected}, {failed}> {{"),
        "        match self.branches().await {".to_owned(),
        "            Ok(branches) => branches.collect().await,".to_owned(),
        format!("            Err(error) => Err({failed} {{"),
        "                error: Box::new(error),".to_owned(),
        "                branches: Vec::new(),".to_owned(),
        "            }),".to_owned(),
        "        }".to_owned(),
        "    }".to_owned(),
    ]);
    lines
}

/// The items a Broadcast op's stub writes beside its call: the branches as they end, one branch, the
/// collected call and the error that carries the branches received.
fn broadcast_items(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<Vec<String>> {
    let response = type_path(messages, op.response_type());
    let result = format!("Result<{response}, CallError<{}>>", error_of(service, op));
    vec![
        branches_item(service, op),
        branch_item(service, op, &result),
        collected_item(service, op, &response),
        collect_failed_item(service, op),
        branch_fn_item(service, op),
        collected_fn_item(service, op),
    ]
}

fn branches_item(service: &Service, op: &Op) -> Vec<String> {
    let branches = branches_of(service, op);
    let branch = branch_of(service, op);
    let collected = collected_of(service, op);
    let failed = collect_failed_of(service, op);
    let branch_fn = branch_fn_of(service, op);
    let collected_fn = collected_fn_of(service, op);
    vec![
        format!("/// The branches of a call of `{}`, as they end.", op.id()),
        format!("pub struct {branches} {{"),
        "    stream: BranchStream,".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl {branches} {{"),
        "    /// The call Ostrel accepted.".to_owned(),
        "    pub fn call_id(&self) -> ostrel_sdk::identifiers::CallId {".to_owned(),
        "        self.stream.call_id()".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// Waits for the call to be decided: its response with every branch, or its error with the branches"
            .to_owned(),
        "    /// received.".to_owned(),
        format!("    pub async fn collect(self) -> Result<{collected}, {failed}> {{"),
        format!("        {collected_fn}(self.stream.collect().await)"),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl ostrel_sdk::Stream for {branches} {{"),
        format!("    type Item = {branch};"),
        String::new(),
        "    fn poll_next(".to_owned(),
        "        mut self: Pin<&mut Self>,".to_owned(),
        "        cx: &mut std::task::Context<'_>,".to_owned(),
        "    ) -> std::task::Poll<Option<Self::Item>> {".to_owned(),
        "        ostrel_sdk::Stream::poll_next(Pin::new(&mut self.stream), cx)".to_owned(),
        format!("            .map(|branch| branch.map({branch_fn}))"),
        "    }".to_owned(),
        "}".to_owned(),
    ]
}

fn branch_item(service: &Service, op: &Op, result: &str) -> Vec<String> {
    let branch = branch_of(service, op);
    vec![
        format!(
            "/// One branch of a call of `{}`: the group that served it and how it ended.",
            op.id()
        ),
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {branch} {{"),
        "    group: String,".to_owned(),
        format!("    result: {result},"),
        "}".to_owned(),
        String::new(),
        format!("impl {branch} {{"),
        "    pub fn group(&self) -> &str {".to_owned(),
        "        &self.group".to_owned(),
        "    }".to_owned(),
        String::new(),
        format!("    pub fn result(&self) -> &{result} {{"),
        "        &self.result".to_owned(),
        "    }".to_owned(),
        String::new(),
        format!("    pub fn into_result(self) -> {result} {{"),
        "        self.result".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]
}

fn collected_item(service: &Service, op: &Op, response: &str) -> Vec<String> {
    let branch = branch_of(service, op);
    let collected = collected_of(service, op);
    vec![
        format!(
            "/// How a call of `{}` was decided: its response, and every branch in the order of the dispatch.",
            op.id()
        ),
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {collected} {{"),
        format!("    outcome: {response},"),
        format!("    branches: Vec<{branch}>,"),
        "}".to_owned(),
        String::new(),
        format!("impl {collected} {{"),
        format!("    pub fn outcome(&self) -> &{response} {{"),
        "        &self.outcome".to_owned(),
        "    }".to_owned(),
        String::new(),
        format!("    pub fn branches(&self) -> &[{branch}] {{"),
        "        &self.branches".to_owned(),
        "    }".to_owned(),
        String::new(),
        format!("    pub fn into_parts(self) -> ({response}, Vec<{branch}>) {{"),
        "        (self.outcome, self.branches)".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]
}

fn collect_failed_item(service: &Service, op: &Op) -> Vec<String> {
    let branch = branch_of(service, op);
    let failed = collect_failed_of(service, op);
    let error = format!("CallError<{}>", error_of(service, op));
    vec![
        format!(
            "/// Why a call of `{}` was not decided with a response: its error, and the branches that were received before it.",
            op.id()
        ),
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {failed} {{"),
        format!("    error: Box<{error}>,"),
        format!("    branches: Vec<{branch}>,"),
        "}".to_owned(),
        String::new(),
        format!("impl {failed} {{"),
        format!("    pub fn error(&self) -> &{error} {{"),
        "        &self.error".to_owned(),
        "    }".to_owned(),
        String::new(),
        format!("    pub fn branches(&self) -> &[{branch}] {{"),
        "        &self.branches".to_owned(),
        "    }".to_owned(),
        String::new(),
        format!("    pub fn into_parts(self) -> ({error}, Vec<{branch}>) {{"),
        "        (*self.error, self.branches)".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl fmt::Display for {failed} {{"),
        "    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {".to_owned(),
        format!(
            "        f.write_str({:?})",
            format!("the call of `{}` was not decided with a response", op.id())
        ),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl std::error::Error for {failed} {{"),
        "    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {".to_owned(),
        "        Some(&*self.error)".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]
}

fn branch_fn_item(service: &Service, op: &Op) -> Vec<String> {
    let branch = branch_of(service, op);
    let branch_fn = branch_fn_of(service, op);
    vec![
        format!("fn {branch_fn}(branch: BranchResult) -> {branch} {{"),
        "    let group = branch.group().to_owned();".to_owned(),
        format!("    {branch} {{"),
        "        group,".to_owned(),
        format!(
            "        result: completed(branch.into_completion(), {}),",
            decoder_of(service, op)
        ),
        "    }".to_owned(),
        "}".to_owned(),
    ]
}

fn collected_fn_item(service: &Service, op: &Op) -> Vec<String> {
    let branch = branch_of(service, op);
    let collected = collected_of(service, op);
    let failed = collect_failed_of(service, op);
    let branch_fn = branch_fn_of(service, op);
    let collected_fn = collected_fn_of(service, op);
    vec![
        format!("fn {collected_fn}("),
        "    collected: Collected,".to_owned(),
        format!(") -> Result<{collected}, {failed}> {{"),
        "    let (outcome, branches) = collected.into_parts();".to_owned(),
        format!(
            "    let branches: Vec<{branch}> = branches.into_iter().map({branch_fn}).collect();"
        ),
        format!(
            "    match completed(outcome, {}) {{",
            decoder_of(service, op)
        ),
        format!("        Ok(outcome) => Ok({collected} {{ outcome, branches }}),"),
        format!(
            "        Err(error) => Err({failed} {{\n            error: Box::new(error),\n            branches,\n        }}),"
        ),
        "    }".to_owned(),
        "}".to_owned(),
    ]
}

/// What the node is told when the handler of an op returns one of the errors the op declares: its type and
/// its encoding.
fn reply(service: &Service, op: &Op) -> Vec<String> {
    let union = error_of(service, op);
    let mut lines = vec![format!(
        "fn {}(error: &{union}) -> DeclaredReply {{",
        replier_of(service, op)
    )];
    if op.declared_errors().is_empty() {
        lines.push("    match *error {}".to_owned());
    } else {
        lines.push("    match error {".to_owned());
        for declared in op.declared_errors() {
            lines.extend([
                format!("        {union}::{}(error) => {{", variant_of(declared)),
                format!(
                    "            DeclaredReply::new({:?}, error.encode_to_vec())",
                    declared.full_name()
                ),
                "        }".to_owned(),
            ]);
        }
        lines.push("    }".to_owned());
    }
    lines.push("}".to_owned());
    lines
}

/// Runs the handler of an op for one invocation: decodes the request, awaits the handler, and encodes what
/// it answered.
fn dispatch(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let request = type_path(messages, op.request_type());
    vec![
        format!(
            "fn {}<H: {}>(",
            dispatcher_of(service, op),
            handler_of(service)
        ),
        "    handler: Arc<H>,".to_owned(),
        "    ctx: Ctx,".to_owned(),
        "    payload: Vec<u8>,".to_owned(),
        ") -> Pin<Box<dyn Future<Output = Handled> + Send>> {".to_owned(),
        "    Box::pin(async move {".to_owned(),
        format!("        let request = match {request}::decode(payload.as_slice()) {{"),
        "            Ok(request) => request,".to_owned(),
        "            Err(source) => {".to_owned(),
        "                return Handled::Undeclared {".to_owned(),
        "                    description: format!(".to_owned(),
        format!(
            "                        \"the request does not decode as `{}`: {{source}}\"",
            op.request_type().full_name()
        ),
        "                    ),".to_owned(),
        "                };".to_owned(),
        "            }".to_owned(),
        "        };".to_owned(),
        format!(
            "        match handler.{}(ctx, request).await {{",
            method_of(op)
        ),
        "            Ok(response) => Handled::Response(response.encode_to_vec()),".to_owned(),
        format!(
            "            Err(error) => error.into_handled({}),",
            replier_of(service, op)
        ),
        "        }".to_owned(),
        "    })".to_owned(),
        "}".to_owned(),
    ]
}

// ---- streaming ops

/// The Rust path of an `Incoming` or a `Sender` of the SDK, which a stub names in full so that it imports
/// nothing a contract without that pattern would leave unused.
const INCOMING: &str = "ostrel_sdk::Incoming";
const SENDER: &str = "ostrel_sdk::Sender";

fn stream_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Stream",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

fn sender_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Sender",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

fn response_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Response",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

/// The items a streaming op generates beside its call, error and dispatch.
fn stream_items_of(service: &Service, op: &Op) -> Vec<String> {
    match pattern_of(op) {
        Pattern::Other => Vec::new(),
        Pattern::RequestStream => vec![stream_of(service, op)],
        Pattern::StreamRequest => vec![sender_of(service, op), response_of(service, op)],
        Pattern::Channel => vec![sender_of(service, op), stream_of(service, op)],
    }
}

/// The method of a handler trait that serves one op, by its pattern.
fn handler_method(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let request = type_path(messages, op.request_type());
    let response = type_path(messages, op.response_type());
    let error = error_of(service, op);
    let mut lines = vec![
        format!("    fn {}(", method_of(op)),
        "        &self,".to_owned(),
        "        ctx: Ctx,".to_owned(),
    ];
    let answer = match pattern_of(op) {
        Pattern::Other => {
            lines.push(format!("        request: {request},"));
            response
        }
        Pattern::RequestStream => {
            lines.push(format!("        request: {request},"));
            lines.push(format!("        out: {SENDER}<{response}>,"));
            "()".to_owned()
        }
        Pattern::StreamRequest => {
            lines.push(format!("        items: {INCOMING}<{request}>,"));
            response
        }
        Pattern::Channel => {
            lines.push(format!("        items: {INCOMING}<{request}>,"));
            lines.push(format!("        out: {SENDER}<{response}>,"));
            "()".to_owned()
        }
    };
    lines.push(format!(
        "    ) -> impl Future<Output = Result<{answer}, HandlerError<{error}>>> + Send;"
    ));
    lines
}

/// The entry of the handlers a trait builds that serves one op, by its pattern.
fn handler_entry(service: &Service, op: &Op) -> Vec<String> {
    let (constructor, parameters) = match pattern_of(op) {
        Pattern::Other => ("for_op", "ctx, payload"),
        Pattern::RequestStream => ("for_request_stream", "ctx, request, out"),
        Pattern::StreamRequest => ("for_stream_request", "ctx, items"),
        Pattern::Channel => ("for_channel", "ctx, items, out"),
    };
    let call = format!(
        "{}(Arc::clone(&handler), {parameters})",
        dispatcher_of(service, op)
    );
    let one_line = format!("                    move |{parameters}| {call}");
    let mut lines = vec![
        format!(
            "                Handler::{constructor}(ostrel_sdk::op_id!({:?}), {{",
            op.id().to_string()
        ),
        "                    let handler = Arc::clone(&handler);".to_owned(),
    ];
    if !op.is_streaming() || one_line.chars().count() <= WIDTH {
        lines.push(one_line);
    } else {
        lines.extend([
            format!("                    move |{parameters}| {{"),
            format!("                        {call}"),
            "                    }".to_owned(),
        ]);
    }
    lines.push("                }),".to_owned());
    lines
}

/// The call of a streaming op, which a caller tightens before awaiting it (a request-stream) or opening it.
fn stream_call(
    contract: &Contract,
    service: &Service,
    op: &Op,
    messages: &MessagesPath,
) -> Vec<String> {
    let call = call_of(service, op);
    let request = type_path(messages, op.request_type());
    let pattern = pattern_of(op);
    let mut lines = vec![format!(
        "/// The call of `{}` a caller tightens before {}.",
        op.id(),
        if pattern == Pattern::RequestStream {
            "awaiting it"
        } else {
            "opening it"
        }
    )];
    lines.extend([
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {call} {{"),
        "    ostrel: Client,".to_owned(),
        "    op: OpId,".to_owned(),
    ]);
    lines.push(if pattern == Pattern::RequestStream {
        format!("    request: {request},")
    } else {
        format!("    first: Option<{request}>,")
    });
    lines.extend([
        "    options: CallOptions,".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl {call} {{"),
        "    /// The end user the call is made for.".to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn on_behalf_of(mut self, user: &str) -> Self {".to_owned(),
        "        self.options.on_behalf_of = Some(user.to_owned());".to_owned(),
        "        self".to_owned(),
        "    }".to_owned(),
    ]);
    lines.extend(call_builders(op));
    if pattern == Pattern::RequestStream {
        lines.push("}".to_owned());
        lines.extend(request_stream_future(contract, service, op, messages));
        return lines;
    }
    lines.extend([
        String::new(),
        "    /// The first item of the call, which travels in its header: an op whose call rules read the"
            .to_owned(),
        "    /// request needs it there.".to_owned(),
        "    #[must_use]".to_owned(),
        format!("    pub fn first(mut self, item: {request}) -> Self {{"),
        "        self.first = Some(item);".to_owned(),
        "        self".to_owned(),
        "    }".to_owned(),
        String::new(),
    ]);
    lines.extend(open_method(contract, service, op));
    lines.push("}".to_owned());
    lines
}

/// The part of a streaming call that makes the sdk's call: the op's request or none, and what the caller
/// tightened.
fn stream_prepared(contract: &Contract, op: &Op) -> Vec<String> {
    let mut lines = Vec::new();
    if pattern_of(op) == Pattern::RequestStream {
        lines.push("let call = Call::of(self.op, self.request.encode_to_vec())".to_owned());
    } else {
        lines.push("let mut call = Call::opening(self.op)".to_owned());
    }
    lines.extend([
        format!(
            "    .request_type({:?}.to_owned())",
            op.request_type().full_name()
        ),
        format!("    {};", compiled_from(contract)),
    ]);
    if pattern_of(op) != Pattern::RequestStream {
        lines.extend([
            "if let Some(first) = self.first {".to_owned(),
            "    call = call.first_item(first.encode_to_vec());".to_owned(),
            "}".to_owned(),
        ]);
    }
    lines.extend([
        "let call = match self.options.apply(call) {".to_owned(),
        "    Ok(call) => call,".to_owned(),
        "    Err(interruption) => return Err(interrupted(interruption)),".to_owned(),
        "};".to_owned(),
    ]);
    lines
}

fn indented(lines: Vec<String>, by: usize) -> impl Iterator<Item = String> {
    lines
        .into_iter()
        .map(move |line| format!("{}{line}", " ".repeat(by)))
}

fn request_stream_future(
    contract: &Contract,
    service: &Service,
    op: &Op,
    _messages: &MessagesPath,
) -> Vec<String> {
    let call = call_of(service, op);
    let stream = stream_of(service, op);
    let mut lines = vec![
        String::new(),
        format!("impl IntoFuture for {call} {{"),
        format!(
            "    type Output = Result<{stream}, CallError<{}>>;",
            error_of(service, op)
        ),
        "    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;".to_owned(),
        String::new(),
        "    fn into_future(self) -> Self::IntoFuture {".to_owned(),
        "        Box::pin(async move {".to_owned(),
    ];
    lines.extend(indented(stream_prepared(contract, op), 12));
    lines.extend([
        "            match self.ostrel.request_stream(call).await {".to_owned(),
        format!("                Ok(inner) => Ok({stream} {{ inner }}),"),
        "                Err(failure) => Err(CallError::Ostrel(failure)),".to_owned(),
        "            }".to_owned(),
        "        })".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn open_method(contract: &Contract, service: &Service, op: &Op) -> Vec<String> {
    let error = error_of(service, op);
    let (opened, constructor, answer) = match pattern_of(op) {
        Pattern::StreamRequest => (
            "stream_request",
            "(sender, response)",
            format!(
                "(\n                    {} {{ inner: sender }},\n                    {} {{ inner: response }},\n                )",
                sender_of(service, op),
                response_of(service, op)
            ),
        ),
        Pattern::Channel | Pattern::Other | Pattern::RequestStream => (
            "channel",
            "(sender, items)",
            format!(
                "(\n                    {} {{ inner: sender }},\n                    {} {{ inner: items }},\n                )",
                sender_of(service, op),
                stream_of(service, op)
            ),
        ),
    };
    let second = if pattern_of(op) == Pattern::StreamRequest {
        response_of(service, op)
    } else {
        stream_of(service, op)
    };
    let mut lines = doc(
        4,
        "Opens the call and answers once Ostrel accepted it, with where the caller sends its items and what answers them.",
    );
    lines.extend(signature(
        "    pub async fn open",
        &["self".to_owned()],
        &format!(
            "Result<({}, {second}), CallError<{error}>>",
            sender_of(service, op)
        ),
    ));
    lines.extend(indented(stream_prepared(contract, op), 8));
    lines.extend([
        format!("        match self.ostrel.{opened}(call).await {{"),
        format!("            Ok({constructor}) => Ok({answer}),"),
        "            Err(failure) => Err(CallError::Ostrel(failure)),".to_owned(),
        "        }".to_owned(),
        "    }".to_owned(),
    ]);
    lines
}

/// What a streaming call answers: the typed stream, the sender, the response.
fn stream_items(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<Vec<String>> {
    let mut items = Vec::new();
    if stream_items_of(service, op).contains(&sender_of(service, op)) {
        items.push(sender_item(service, op, messages));
    }
    match pattern_of(op) {
        Pattern::RequestStream | Pattern::Channel => {
            items.push(stream_item(service, op, messages));
        }
        Pattern::StreamRequest => items.push(response_item(service, op, messages)),
        Pattern::Other => {}
    }
    items
}

fn cancel_method(receiver: &str) -> Vec<String> {
    vec![
        "    /// Asks Ostrel to stop the call. A reason longer than the gateway keeps is refused and nothing is sent."
            .to_owned(),
        "    pub async fn cancel(".to_owned(),
        "        &self,".to_owned(),
        "        reason: &str,".to_owned(),
        "    ) -> Result<CallSnapshot, CancelError> {".to_owned(),
        "        let reason = ostrel_sdk::CancelReason::try_from(reason.to_owned())?;".to_owned(),
        format!("        Ok(self.{receiver}.cancel(reason).await?)"),
        "    }".to_owned(),
    ]
}

fn call_id_method(receiver: &str) -> Vec<String> {
    vec![
        "    /// The call Ostrel accepted.".to_owned(),
        "    pub fn call_id(&self) -> ostrel_sdk::identifiers::CallId {".to_owned(),
        format!("        self.{receiver}.call_id()"),
        "    }".to_owned(),
    ]
}

fn stream_item(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let stream = stream_of(service, op);
    let response = type_path(messages, op.response_type());
    let mut lines = vec![
        format!(
            "/// The items of a call of `{}`, as the Responder sends them: each is read, and the stream ends with the call.",
            op.id()
        ),
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {stream} {{"),
        "    inner: ostrel_sdk::ItemStream,".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl {stream} {{"),
    ];
    lines.extend(call_id_method("inner"));
    lines.push(String::new());
    lines.extend(cancel_method("inner"));
    lines.extend([
        "}".to_owned(),
        String::new(),
        format!("impl ostrel_sdk::Stream for {stream} {{"),
        format!(
            "    type Item = Result<{response}, CallError<{}>>;",
            error_of(service, op)
        ),
        String::new(),
        "    fn poll_next(".to_owned(),
        "        mut self: Pin<&mut Self>,".to_owned(),
        "        cx: &mut std::task::Context<'_>,".to_owned(),
        "    ) -> std::task::Poll<Option<Self::Item>> {".to_owned(),
        "        ostrel_sdk::Stream::poll_next(Pin::new(&mut self.inner), cx)".to_owned(),
        format!(
            "            .map(|item| item.map(|item| streamed(item, {})))",
            decoder_of(service, op)
        ),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn response_item(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let response_type = response_of(service, op);
    let response = type_path(messages, op.response_type());
    let mut lines = vec![
        format!(
            "/// What answers a call of `{}`, once the caller half-closed and the Responder completed.",
            op.id()
        ),
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {response_type} {{"),
        "    inner: ostrel_sdk::ResponseWait,".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl {response_type} {{"),
    ];
    lines.extend(call_id_method("inner"));
    lines.push(String::new());
    lines.extend(cancel_method("inner"));
    lines.extend([
        "}".to_owned(),
        String::new(),
        format!("impl Future for {response_type} {{"),
        format!(
            "    type Output = Result<{response}, CallError<{}>>;",
            error_of(service, op)
        ),
        String::new(),
        "    fn poll(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Self::Output> {".to_owned(),
        "        Pin::new(&mut self.inner)".to_owned(),
        "            .poll(cx)".to_owned(),
        format!(
            "            .map(|completion| completed(completion, {}))",
            decoder_of(service, op)
        ),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn sender_item(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let sender = sender_of(service, op);
    let request = type_path(messages, op.request_type());
    let mut lines = vec![
        format!(
            "/// Where a caller sends the items of a call of `{}`: `send` waits for the credit the Responder grants.",
            op.id()
        ),
        "#[derive(Debug)]".to_owned(),
        format!("pub struct {sender} {{"),
        "    inner: ostrel_sdk::ItemSender,".to_owned(),
        "}".to_owned(),
        String::new(),
        format!("impl {sender} {{"),
    ];
    lines.extend(call_id_method("inner"));
    lines.extend([
        String::new(),
        "    /// Sends one item once the credit covers it, waiting while it does not.".to_owned(),
        format!(
            "    pub async fn send(&mut self, item: {request}) -> Result<(), ostrel_sdk::SendError> {{"
        ),
        "        self.inner.send(item.encode_to_vec()).await".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// Sends nothing more: the half-close of the caller's side of the call. A sender dropped before"
            .to_owned(),
        "    /// it was closed cancels the call.".to_owned(),
        "    pub fn close(&mut self) -> Result<(), ostrel_sdk::SendError> {".to_owned(),
        "        self.inner.close()".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

/// Runs the handler of a streaming op for one invocation: decodes what the runtime hands it, wraps the ends
/// of the stream in the types of the op, and encodes what the handler answered.
fn stream_dispatch(service: &Service, op: &Op, messages: &MessagesPath) -> Vec<String> {
    let request = type_path(messages, op.request_type());
    let response = type_path(messages, op.response_type());
    let pattern = pattern_of(op);
    let mut lines = vec![
        format!(
            "fn {}<H: {}>(",
            dispatcher_of(service, op),
            handler_of(service)
        ),
        "    handler: Arc<H>,".to_owned(),
        "    ctx: Ctx,".to_owned(),
    ];
    if pattern == Pattern::RequestStream {
        lines.push("    payload: Vec<u8>,".to_owned());
    } else {
        lines.push("    items: ostrel_sdk::RawIncoming,".to_owned());
    }
    if pattern != Pattern::StreamRequest {
        lines.push("    out: ostrel_sdk::RawSender,".to_owned());
    }
    lines.extend([
        ") -> Pin<Box<dyn Future<Output = Handled> + Send>> {".to_owned(),
        "    Box::pin(async move {".to_owned(),
    ]);
    if pattern == Pattern::RequestStream {
        lines.extend([
            format!("        let request = match {request}::decode(payload.as_slice()) {{"),
            "            Ok(request) => request,".to_owned(),
            "            Err(source) => {".to_owned(),
            "                return Handled::Undeclared {".to_owned(),
            "                    description: format!(".to_owned(),
            format!(
                "                        \"the request does not decode as `{}`: {{source}}\"",
                op.request_type().full_name()
            ),
            "                    ),".to_owned(),
            "                };".to_owned(),
            "            }".to_owned(),
            "        };".to_owned(),
        ]);
    } else {
        lines.extend([
            "        let items = items.decoding(|bytes| {".to_owned(),
            format!("            {request}::decode(bytes).map_err(|source| source.to_string())"),
            "        });".to_owned(),
        ]);
    }
    if pattern != Pattern::StreamRequest {
        lines.push(format!(
            "        let out = out.encoding(|item: &{response}| item.encode_to_vec());"
        ));
    }
    let arguments = match pattern {
        Pattern::RequestStream => "ctx, request, out",
        Pattern::StreamRequest => "ctx, items",
        Pattern::Channel | Pattern::Other => "ctx, items, out",
    };
    lines.push(format!(
        "        match handler.{}({arguments}).await {{",
        method_of(op)
    ));
    lines.push(if pattern == Pattern::StreamRequest {
        "            Ok(response) => Handled::Response(response.encode_to_vec()),".to_owned()
    } else {
        "            Ok(()) => Handled::Response(Vec::new()),".to_owned()
    });
    lines.extend([
        format!(
            "            Err(error) => error.into_handled({}),",
            replier_of(service, op)
        ),
        "        }".to_owned(),
        "    })".to_owned(),
        "}".to_owned(),
    ]);
    lines
}

fn streamed() -> Vec<String> {
    STREAMED.lines().map(str::to_owned).collect()
}

const STREAMED: &str = r"/// An item of a stream read as a response, or the end of the call read as the error it is.
fn streamed<R, E>(
    item: Result<Vec<u8>, ostrel_sdk::StreamEnded>,
    declared: fn(&DeclaredError) -> Result<E, Interruption>,
) -> Result<R, CallError<E>>
where
    R: prost::Message + Default,
{
    completed(
        match item {
            Ok(payload) => Completion::Response(payload),
            Err(ended) => ended.into_completion(),
        },
        declared,
    )
}";

fn descriptor_source(contract: &Contract) -> String {
    let mut lines = vec![
        format!(
            "// Generated by protoc-gen-ostrel from the contract `{}`. Do not edit.",
            contract.package()
        ),
        format!("// {}", contract.descriptor_set().content_hash()),
        String::new(),
    ];
    lines.extend(descriptor_body(contract));
    let mut source = lines.join("\n");
    source.push('\n');
    source
}

/// The declaration of the descriptor set, which the stub's own header and hash introduce when it holds it.
fn descriptor_body(contract: &Contract) -> Vec<String> {
    let mut lines = vec![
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
    lines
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

fn handler_of(service: &Service) -> String {
    format!("{}Handler", namespace_of(service))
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

fn handle_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Handle",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

fn attachment_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Attachment",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

/// The client method that attaches to a running call of the op, which no op's own method may be named like.
fn attach_method_of(op: &Op) -> String {
    let method = method_of(op);
    format!("attach_{}", method.trim_start_matches("r#"))
}

fn branches_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Branches",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

fn branch_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Branch",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

fn collected_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}Collected",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

fn collect_failed_of(service: &Service, op: &Op) -> String {
    format!(
        "{}{}CollectFailed",
        namespace_of(service),
        names::upper_camel(op.method())
    )
}

fn branch_fn_of(service: &Service, op: &Op) -> String {
    names::snake(&format!("{}_{}_branch", service.name(), op.method()))
}

fn collected_fn_of(service: &Service, op: &Op) -> String {
    names::snake(&format!("{}_{}_collected", service.name(), op.method()))
}

fn decoder_of(service: &Service, op: &Op) -> String {
    names::snake(&format!("{}_{}_error", service.name(), op.method()))
}

fn dispatcher_of(service: &Service, op: &Op) -> String {
    names::snake(&format!("{}_{}_dispatch", service.name(), op.method()))
}

fn replier_of(service: &Service, op: &Op) -> String {
    names::snake(&format!("{}_{}_reply", service.name(), op.method()))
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

/// The Rust path of a message type, through the modules `prost-build` nests it in. In the module the
/// messages are in, a path starts at the first of them.
fn type_path(messages: &MessagesPath, message: &MessageType) -> String {
    let mut path = String::new();
    if !messages.is_this_module() {
        path.push_str(messages.as_str());
    }
    let innermost = message.nesting().len();
    for (position, part) in message.nesting().iter().enumerate() {
        if !path.is_empty() {
            path.push_str("::");
        }
        if position + 1 == innermost {
            path.push_str(&names::upper_camel(part));
        } else {
            path.push_str(&names::snake(part));
        }
    }
    path
}

const INTERRUPTED: &str = r"/// The outcome the sdk stands in for when it cannot pass on a call or a result.
fn interrupted<E>(interruption: Interruption) -> CallError<E> {
    CallError::Ostrel(Failure::interrupted(interruption))
}";

const MISSING_IDEMPOTENCY_KEY: &str = r#"/// What awaiting a call answers when the op's idempotency key field is empty.
fn missing_idempotency_key<E>(op: &str, field: &str) -> CallError<E> {
    interrupted(Interruption::InvalidRequest {
        detail: format!("the idempotency key field `{field}` of `{op}` is empty"),
    })
}"#;

const COMPLETED: &str = r#"/// The op's response, the error it declares, or the outcome Ostrel ended the call with.
fn completed<R, E>(
    completion: Completion,
    declared: fn(&DeclaredError) -> Result<E, Interruption>,
) -> Result<R, CallError<E>>
where
    R: prost::Message + Default,
{
    match completion {
        Completion::Response(payload) => R::decode(payload.as_slice()).map_err(|source| {
            interrupted(Interruption::UnreadableResponse {
                reason: format!("the response does not decode: {source}"),
                executed: ostrel_sdk::Executed::Yes,
            })
        }),
        Completion::Declared(error) => match declared(&error) {
            Ok(app) => Err(CallError::App(error.declared(app))),
            Err(interruption) => Err(interrupted(interruption)),
        },
        Completion::Failed(failure) => Err(CallError::Ostrel(failure)),
    }
}"#;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
