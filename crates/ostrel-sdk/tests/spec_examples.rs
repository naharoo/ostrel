//! Every Rust block of the spec's caller and responder API is the whole text of an example file the tree
//! compiles, or one of the streaming blocks listed here, which no Rust call implements yet. A change of the sdk
//! that breaks an example fails the build, a change of an example the spec does not show fails here, and so
//! does a line added to a block or a block added that nothing compiles.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

const SPEC: &str = "docs/spec/30-sdks-codegen.md";

fn from_the_repository(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

/// The lines of an example between its markers, as the spec shows them: indented by four spaces less.
fn shown(example: &str) -> Result<String, Box<dyn Error>> {
    let source = fs::read_to_string(from_the_repository(example))?;
    let mut lines = source
        .lines()
        .skip_while(|line| line.trim() != "// spec:begin")
        .skip(1)
        .take_while(|line| line.trim() != "// spec:end")
        .map(|line| line.strip_prefix("    ").unwrap_or(line));
    let first = lines
        .next()
        .ok_or("the example has no text between its markers")?;
    Ok(std::iter::once(first)
        .chain(lines)
        .collect::<Vec<_>>()
        .join("\n"))
}

const CALLER_EXAMPLE: &str = "crates/ostrel-sdk/examples/caller_api.rs";
const RESPONDER_EXAMPLE: &str = "crates/ostrel-sdk/examples/responder_api.rs";

/// The blocks the Rust sdk does not compile until it implements streaming.
const UNCOMPILED_CALLER: &str = "// request-stream
let mut s = orders.watch(req).await?;              // impl Stream<Item = Result<OrderEvent, _>>; credits granted as consumed
// stream-request / channel
let (tx, rx) = orders.sync().open().await?;        // tx: Sink<Item>; rx: Stream / final response future";
const UNCOMPILED_RESPONDER: &str = "async fn watch(&self, ctx: Ctx, req: WatchRequest, out: Sender<OrderEvent>) -> Result<(), HandlerError<WatchError>> {
    while let Some(ev) = feed.next().await { out.send(ev).await?; }    // send awaits credits
    Ok(())
}";

/// Whether `line` opens a fenced block of Rust: its info string, trimmed, starts with `rust` or `rs`.
fn opens_rust(line: &str) -> bool {
    line.strip_prefix("```")
        .map(str::trim)
        .is_some_and(|info| info.starts_with("rust") || info.starts_with("rs"))
}

/// The Rust blocks of the section that starts at `heading`, as the text between their fences.
fn rust_blocks(spec: &str, heading: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in spec
        .lines()
        .skip_while(|line| !line.starts_with(heading))
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
    {
        match (&mut current, line.trim()) {
            (None, fence) if opens_rust(fence) => current = Some(Vec::new()),
            (Some(lines), "```") => {
                blocks.push(lines.join("\n"));
                current = None;
            }
            (Some(lines), _) => lines.push(line),
            (None, _) => {}
        }
    }
    blocks
}

fn assert_blocks(heading: &str, compiled: &str, uncompiled: &str) -> Result<(), Box<dyn Error>> {
    let spec = fs::read_to_string(from_the_repository(SPEC))?;
    let compiled = shown(compiled)?;

    let blocks = rust_blocks(&spec, heading);

    assert_eq!(blocks, [compiled, uncompiled.to_owned()]);
    Ok(())
}

#[test]
fn the_caller_blocks_of_the_spec_are_the_compiled_example_and_the_streaming_calls_no_rust_call_has_yet()
-> Result<(), Box<dyn Error>> {
    assert_blocks("## 30.5 ", CALLER_EXAMPLE, UNCOMPILED_CALLER)
}

#[test]
fn the_responder_blocks_of_the_spec_are_the_compiled_example_and_the_streaming_handler_no_rust_trait_has_yet()
-> Result<(), Box<dyn Error>> {
    assert_blocks("## 30.7 ", RESPONDER_EXAMPLE, UNCOMPILED_RESPONDER)
}

#[test]
fn every_fence_of_rust_is_a_rust_block_whatever_the_rest_of_its_info_string_says() {
    let spec = [
        "## 30.5 Callers",
        "```rust",
        "plain();",
        "```",
        "```rs",
        "short();",
        "```",
        "```rust,ignore",
        "ignored();",
        "```",
        "``` rust",
        "spaced();",
        "```",
        "```sh",
        "not_rust();",
        "```",
        "```",
        "unlabelled();",
        "```",
        "## 30.6 Next",
        "```rust",
        "other_section();",
        "```",
    ]
    .join("\n");

    assert_eq!(
        rust_blocks(&spec, "## 30.5 "),
        ["plain();", "short();", "ignored();", "spaced();"]
    );
}
