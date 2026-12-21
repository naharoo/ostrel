//! Two rules `protoc` enforces and the pure-Rust compiler (`protox`) this workspace builds with does not: a
//! reserved field name, and a reserved number (inclusive for an enum, exclusive for a message). A `.proto` of
//! `proto/` that only `protox` accepts cannot be compiled by any other SDK or user of the published files.
//!
//! This is **not** `protoc`: it re-implements those two rules over the descriptors `protox` builds, and it
//! catches no other `protoc`-only rejection. Real `protoc` 28.3 passes `proto/ostrel`, `proto/examples` and
//! `proto/examples-next`; running it in CI would close the class this test only samples.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use prost_types::{DescriptorProto, EnumDescriptorProto, FileDescriptorProto};

fn proto_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../proto")
}

fn proto_files_under(directory: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    let mut found = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "proto")
            {
                found.push(path);
            }
        }
    }
    found
        .into_iter()
        .map(|path| Ok(path.strip_prefix(directory)?.to_string_lossy().into_owned()))
        .collect()
}

fn compiled(
    include: &[PathBuf],
    files: &[String],
) -> Result<Vec<FileDescriptorProto>, Box<dyn Error>> {
    let mut compiler = protox::Compiler::new(include)?;
    compiler.include_imports(false).open_files(files)?;
    Ok(compiler.file_descriptor_set().file)
}

fn every_proto_of_the_tree() -> Result<Vec<FileDescriptorProto>, Box<dyn Error>> {
    let root = proto_root();
    let mut files = Vec::new();
    for (directory, include) in [
        ("ostrel", vec![root.clone()]),
        ("examples", vec![root.join("examples"), root.clone()]),
        (
            "examples-next",
            vec![root.join("examples-next"), root.clone()],
        ),
    ] {
        let names: Vec<String> = proto_files_under(&root.join(directory))?
            .into_iter()
            .map(|name| {
                if directory == "ostrel" {
                    format!("ostrel/{name}")
                } else {
                    name
                }
            })
            .collect();
        files.extend(compiled(&include, &names)?);
    }
    Ok(files)
}

fn message_violations(path: &str, message: &DescriptorProto, found: &mut Vec<String>) {
    let here = format!("{path}.{}", message.name());
    for field in &message.field {
        if message
            .reserved_name
            .iter()
            .any(|reserved| reserved == field.name())
        {
            found.push(format!(
                "{here}: Field name \"{}\" is reserved.",
                field.name()
            ));
        }
        if message
            .reserved_range
            .iter()
            .any(|range| range.start() <= field.number() && field.number() < range.end())
        {
            found.push(format!(
                "{here}: Field number {} is reserved.",
                field.number()
            ));
        }
    }
    for enumeration in &message.enum_type {
        enum_violations(&here, enumeration, found);
    }
    for nested in &message.nested_type {
        message_violations(&here, nested, found);
    }
}

fn enum_violations(path: &str, enumeration: &EnumDescriptorProto, found: &mut Vec<String>) {
    let here = format!("{path}.{}", enumeration.name());
    for value in &enumeration.value {
        if enumeration
            .reserved_name
            .iter()
            .any(|reserved| reserved == value.name())
        {
            found.push(format!(
                "{here}: Enum value \"{}\" is reserved.",
                value.name()
            ));
        }
        if enumeration
            .reserved_range
            .iter()
            .any(|range| range.start() <= value.number() && value.number() <= range.end())
        {
            found.push(format!(
                "{here}: Enum value number {} is reserved.",
                value.number()
            ));
        }
    }
}

#[test]
fn no_proto_declares_a_name_or_a_number_it_reserves() -> Result<(), Box<dyn Error>> {
    let mut found = Vec::new();
    for file in every_proto_of_the_tree()? {
        for message in &file.message_type {
            message_violations(file.name(), message, &mut found);
        }
        for enumeration in &file.enum_type {
            enum_violations(file.name(), enumeration, &mut found);
        }
    }

    assert_eq!(found, Vec::<String>::new());
    Ok(())
}
