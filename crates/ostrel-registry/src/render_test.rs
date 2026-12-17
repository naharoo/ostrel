use std::collections::BTreeMap;
use std::path::PathBuf;

use prost_reflect::DescriptorPool;
use prost_reflect::prost_types::FileDescriptorProto;
use protox::Compiler;
use protox::file::{
    ChainFileResolver, File, FileResolver, GoogleFileResolver, IncludeFileResolver,
};

use super::*;

/// Source files kept in memory, tried before every other place a file is looked for.
struct Memory(BTreeMap<String, String>);

impl FileResolver for Memory {
    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        match self.0.get(name) {
            Some(source) => File::from_source(name, source),
            None => Err(protox::Error::file_not_found(name)),
        }
    }
}

fn manifest(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn options_proto() -> IncludeFileResolver {
    IncludeFileResolver::new(manifest("../../proto"))
}

fn compile_with(
    sources: &[(&str, &str)],
    entry: &str,
    extra: Vec<IncludeFileResolver>,
) -> DescriptorPool {
    let mut chain = ChainFileResolver::new();
    chain.add(Memory(
        sources
            .iter()
            .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
            .collect(),
    ));
    for resolver in extra {
        chain.add(resolver);
    }
    chain.add(options_proto());
    chain.add(GoogleFileResolver::new());
    let mut compiler = Compiler::with_file_resolver(chain);
    compiler.include_imports(true);
    compiler.open_file(entry).expect("the source compiles");
    compiler.descriptor_pool()
}

fn compile(source: &str) -> DescriptorPool {
    compile_with(&[("demo.proto", source)], "demo.proto", Vec::new())
}

fn rendered(pool: &DescriptorPool, file: &str) -> String {
    render_file(
        &pool
            .get_file_by_name(file)
            .expect("the file is in the pool"),
    )
    .expect("the file renders")
}

/// The descriptor of `file` without the positions of its source, which a render does not keep.
fn bare(pool: &DescriptorPool, file: &str) -> FileDescriptorProto {
    let mut proto = pool
        .get_file_by_name(file)
        .expect("the file is in the pool")
        .file_descriptor_proto()
        .clone();
    proto.source_code_info = None;
    proto
}

/// Renders `file` of `pool`, compiles what it printed, and gives what the second compile made of it.
fn round_trip(
    pool: &DescriptorPool,
    file: &str,
    extra: Vec<IncludeFileResolver>,
) -> FileDescriptorProto {
    let text = rendered(pool, file);
    let again = compile_with(&[(file, &text)], file, extra);
    bare(&again, file)
}

const DEMO: &str = r#"
syntax = "proto3";
package acme.demo.v1;
import "ostrel/options.proto";
option java_package = "io.acme.demo";

message Request {
  string id = 1;
  repeated string tags = 2;
  map<string, uint32> counts = 3;
  optional string note = 4;
  oneof choice { string a = 5; uint32 b = 6; }
  Inner inner = 7;
  Kind kind = 8;
  reserved 20 to 30;
  reserved "old";
  message Inner { string x = 1; }
  enum Kind { KIND_UNSPECIFIED = 0; ONE = 1; }
}

message Response {}

service Demo {
  option deprecated = true;
  rpc Call(Request) returns (Response) {
    option (ostrel.op) = {
      delivery: AT_LEAST_ONCE
      errors: ["acme.demo.v1.Oops"]
    };
  }
  rpc Watch(Request) returns (stream Response);
}
"#;

const DEMO_RENDERED: &str = r#"syntax = "proto3";

package acme.demo.v1;

import "ostrel/options.proto";

option java_package = "io.acme.demo";

message Request {
  string id = 1;
  repeated string tags = 2;
  map<string, uint32> counts = 3;
  optional string note = 4;
  oneof choice {
    string a = 5;
    uint32 b = 6;
  }
  Request.Inner inner = 7;
  Request.Kind kind = 8;

  reserved 20 to 30;
  reserved "old";

  message Inner {
    string x = 1;
  }

  enum Kind {
    KIND_UNSPECIFIED = 0;
    ONE = 1;
  }
}

message Response {}

service Demo {
  option deprecated = true;

  rpc Call(Request) returns (Response) {
    option (ostrel.op) = {
      delivery: AT_LEAST_ONCE
      errors: ["acme.demo.v1.Oops"]
    };
  }

  rpc Watch(Request) returns (stream Response);
}
"#;

#[test]
fn a_contract_is_printed_as_source_in_the_form_the_ui_shows() {
    assert_eq!(rendered(&compile(DEMO), "demo.proto"), DEMO_RENDERED);
}

#[test]
fn what_is_printed_compiles_to_the_descriptor_it_was_printed_from() {
    let pool = compile(DEMO);

    assert_eq!(
        round_trip(&pool, "demo.proto", Vec::new()),
        bare(&pool, "demo.proto")
    );
}

#[test]
fn every_example_contract_and_its_next_revision_prints_and_compiles_back_to_an_equal_descriptor() {
    let mut checked = 0;
    for (directory, listing) in [
        ("contracts", "contracts"),
        ("contracts_next", "contracts_next"),
    ] {
        let root = manifest(&format!("../ostrel-codegen/{listing}"));
        let mut files = Vec::new();
        collect_protos(&root, &root, &mut files);
        for file in files {
            let resolvers = |dir: &str| {
                vec![IncludeFileResolver::new(manifest(&format!(
                    "../ostrel-codegen/{dir}"
                )))]
            };
            let mut chain = ChainFileResolver::new();
            for resolver in resolvers(directory) {
                chain.add(resolver);
            }
            chain.add(options_proto());
            chain.add(GoogleFileResolver::new());
            let mut compiler = Compiler::with_file_resolver(chain);
            compiler.include_imports(true);
            compiler
                .open_file(&file)
                .expect("the example contract compiles");
            let pool = compiler.descriptor_pool();

            assert_eq!(
                round_trip(&pool, &file, resolvers(directory)),
                bare(&pool, &file),
                "{directory}/{file}"
            );
            checked += 1;
        }
    }
    assert!(checked >= 7, "only {checked} example contracts were found");
}

fn collect_protos(root: &std::path::Path, directory: &std::path::Path, found: &mut Vec<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(directory)
        .expect("the directory reads")
        .map(|entry| entry.expect("an entry reads").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_protos(root, &path, found);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "proto")
        {
            found.push(
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
}

#[test]
fn the_constructs_a_contract_may_use_survive_a_round_trip() {
    let source = r#"
syntax = "proto3";
package t.v1;
import "ostrel/options.proto";
enum Color {
  option allow_alias = true;
  COLOR_UNSPECIFIED = 0;
  RED = 1;
  CRIMSON = 1 [deprecated = true];
  reserved 5, 10 to 20;
  reserved "PINK";
}
message Wide {
  option deprecated = true;
  int32 a = 1 [deprecated = true];
  repeated int64 packed_unset = 2 [packed = false];
  repeated double d = 3;
  bytes raw = 4;
  float f = 5;
  sint32 s = 6;
  fixed64 x = 7;
  bool flag = 8;
  Color color = 9;
  map<string, Wide> children = 10;
  map<int32, Color> shades = 11;
  oneof either { string left = 12; Wide right = 13; }
  string tricky_name = 14 [json_name = "trickyOverride"];
  reserved 100 to max;
}
message Quoted {
  string text = 1;
}
service S {
  option (ostrel.service_defaults) = {
    errors: ["a.b.C", "quote\"back\\slash\nnewline"]
    group_selection: {mode: PREFERRED, preferred: ["g1", "g2"]}
    quotas: [{name: "q1", kind: RATE, key: "claims.sub", rate_per_second: 1.5, burst: 3},
             {name: "q2", kind: CONCURRENCY, key: "'x'", max_in_flight: 4}]
  };
  rpc Up(stream Wide) returns (Quoted);
  rpc Down(Wide) returns (stream Quoted);
  rpc Both(stream Wide) returns (stream Quoted) { option deprecated = true; }
}
"#;
    let pool = compile(source);

    assert_eq!(
        round_trip(&pool, "demo.proto", Vec::new()),
        bare(&pool, "demo.proto")
    );
}

#[test]
fn a_type_of_another_package_is_named_in_full_and_a_type_of_the_package_by_its_path_in_it() {
    let pool = compile_with(
        &[
            (
                "other.proto",
                "syntax = \"proto3\"; package other.v1; message Remote { string x = 1; }",
            ),
            (
                "demo.proto",
                "syntax = \"proto3\"; package acme.demo.v1; import \"other.proto\"; message Local { other.v1.Remote r = 1; Local.Nested n = 2; message Nested {} }",
            ),
        ],
        "demo.proto",
        Vec::new(),
    );

    let text = rendered(&pool, "demo.proto");

    assert!(text.contains("  .other.v1.Remote r = 1;"), "{text}");
    assert!(text.contains("  Local.Nested n = 2;"), "{text}");
}

#[test]
fn a_name_that_a_nested_type_would_shadow_is_written_in_full() {
    let source = "syntax = \"proto3\"; package p.v1; message Item { string x = 1; } message Holder { message Item { string y = 1; } p.v1.Item outer = 1; Item inner = 2; }";
    let pool = compile(source);

    let text = rendered(&pool, "demo.proto");

    assert!(text.contains("  .p.v1.Item outer = 1;"), "{text}");
    assert!(text.contains("  Holder.Item inner = 2;"), "{text}");
    assert_eq!(
        round_trip(&pool, "demo.proto", Vec::new()),
        bare(&pool, "demo.proto")
    );
}

#[test]
fn a_public_import_is_printed_as_one() {
    let pool = compile_with(
        &[
            (
                "base.proto",
                "syntax = \"proto3\"; package b.v1; message B {}",
            ),
            (
                "demo.proto",
                "syntax = \"proto3\"; package d.v1; import public \"base.proto\"; message D { b.v1.B b = 1; }",
            ),
        ],
        "demo.proto",
        Vec::new(),
    );

    assert!(rendered(&pool, "demo.proto").contains("import public \"base.proto\";"));
}

#[test]
fn a_proto2_file_says_so_and_keeps_its_labels() {
    let pool = compile(
        "syntax = \"proto2\"; package p.v1; message M { required string a = 1; optional string b = 2; repeated string c = 3; }",
    );

    let text = rendered(&pool, "demo.proto");

    assert!(text.starts_with("syntax = \"proto2\";\n"), "{text}");
    assert!(text.contains("  required string a = 1;"), "{text}");
    assert!(text.contains("  optional string b = 2;"), "{text}");
    assert_eq!(
        round_trip(&pool, "demo.proto", Vec::new()),
        bare(&pool, "demo.proto")
    );
}

#[test]
fn a_default_value_a_group_and_extensions_are_refused_by_name_and_never_printed_wrong() {
    for (source, what) in [
        (
            "syntax = \"proto2\"; package p.v1; message M { optional string a = 1 [default = \"x\"]; }",
            "a default value",
        ),
        (
            "syntax = \"proto2\"; package p.v1; message M { optional group G = 1 { optional string a = 2; } }",
            "a group",
        ),
        (
            "syntax = \"proto2\"; package p.v1; message M { extensions 100 to 199; }",
            "extension ranges",
        ),
        (
            "syntax = \"proto2\"; package p.v1; message M { optional string a = 1; extensions 100 to 199; } extend M { optional string b = 100; }",
            "extensions",
        ),
    ] {
        let pool = compile(source);

        assert_eq!(
            render_file(&pool.get_file_by_name("demo.proto").unwrap()),
            Err(RenderError::Unsupported {
                what: what.to_owned()
            }),
            "{source}"
        );
    }
}

#[test]
fn a_package_is_the_file_or_files_that_declare_it() {
    let pool = compile_with(
        &[
            ("a.proto", "syntax = \"proto3\"; package p.v1; message A {}"),
            (
                "b.proto",
                "syntax = \"proto3\"; package p.v1; import \"a.proto\"; message B {}",
            ),
        ],
        "b.proto",
        Vec::new(),
    );

    let text = render_package(&pool, "p.v1").unwrap();

    assert_eq!(
        text,
        "// a.proto\nsyntax = \"proto3\";\n\npackage p.v1;\n\nmessage A {}\n\n// b.proto\nsyntax = \"proto3\";\n\npackage p.v1;\n\nimport \"a.proto\";\n\nmessage B {}\n"
    );
}

#[test]
fn a_package_of_one_file_is_that_file_alone() {
    let pool = compile(DEMO);

    assert_eq!(
        render_package(&pool, "acme.demo.v1").unwrap(),
        DEMO_RENDERED
    );
}

#[test]
fn a_package_no_file_declares_is_not_rendered() {
    assert_eq!(
        render_package(&compile(DEMO), "nobody.v1"),
        Err(RenderError::NoSuchPackage {
            package: "nobody.v1".to_owned()
        })
    );
}
