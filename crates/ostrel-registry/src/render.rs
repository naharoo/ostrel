//! A descriptor pool printed back as `.proto` source, for the UI and the Admin API to show a revision of a
//! contract. No crate prints a pool that has options, so this is written over `prost-reflect`; what it prints
//! compiles to the descriptors it was printed from, which its tests show for every example contract.
//!
//! Comments and the layout of the original are not kept: a descriptor holds neither. What a contract may use is
//! printed; what it does not use (a default value, groups, extensions) is refused by name, never printed wrong.

use std::fmt::Write as _;

use prost_reflect::prost_types::FileDescriptorProto;
use prost_reflect::{
    Cardinality, DescriptorPool, DynamicMessage, EnumDescriptor, FieldDescriptor, FileDescriptor,
    Kind, MessageDescriptor, ServiceDescriptor, Syntax, Value,
};

/// Appends formatted text to a `String`, which takes every write, so there is no failure to report.
macro_rules! put {
    ($into:expr, $($text:tt)*) => {
        $into.write_fmt(format_args!($($text)*)).unwrap_or_default()
    };
}

const INDENT: &str = "  ";
const MAX_FIELD_NUMBER: u32 = 536_870_911;

/// Why a file is not printed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
    #[error("the file uses {what}, which is not printed")]
    Unsupported { what: String },
    #[error("no file declares the package `{package}`")]
    NoSuchPackage { package: String },
}

fn unsupported<T>(what: &str) -> Result<T, RenderError> {
    Err(RenderError::Unsupported {
        what: what.to_owned(),
    })
}

/// The source of the file or files of `pool` that declare `package`, by file name; with several, each is headed
/// by a comment naming it.
pub fn render_package(pool: &DescriptorPool, package: &str) -> Result<String, RenderError> {
    let mut files: Vec<FileDescriptor> = pool
        .files()
        .filter(|file| file.package_name() == package)
        .collect();
    files.sort_by(|a, b| a.name().cmp(b.name()));
    match files.as_slice() {
        [] => Err(RenderError::NoSuchPackage {
            package: package.to_owned(),
        }),
        [only] => render_file(only),
        several => several
            .iter()
            .map(|file| render_file(file).map(|text| format!("// {}\n{text}", file.name())))
            .collect::<Result<Vec<_>, _>>()
            .map(|texts| texts.join("\n")),
    }
}

/// The source of one file.
pub fn render_file(file: &FileDescriptor) -> Result<String, RenderError> {
    if file.extensions().next().is_some() {
        return unsupported("extensions");
    }
    let mut printer = Printer {
        package: file.package_name().to_owned(),
        enclosing: Vec::new(),
    };
    let mut sections: Vec<String> = Vec::new();
    sections.push(match file.syntax() {
        Syntax::Proto2 => "syntax = \"proto2\";\n".to_owned(),
        Syntax::Proto3 => "syntax = \"proto3\";\n".to_owned(),
    });
    if !file.package_name().is_empty() {
        sections.push(format!("package {};\n", file.package_name()));
    }
    let imports = imports_of(file.file_descriptor_proto());
    if !imports.is_empty() {
        sections.push(imports);
    }
    let mut options = String::new();
    Printer::options(&file.options(), 0, &mut options)?;
    if !options.is_empty() {
        sections.push(options);
    }
    for message in file.messages() {
        let mut text = String::new();
        printer.message(&message, 0, &mut text)?;
        sections.push(text);
    }
    for enumeration in file.enums() {
        let mut text = String::new();
        Printer::enumeration(&enumeration, 0, &mut text)?;
        sections.push(text);
    }
    for service in file.services() {
        let mut text = String::new();
        printer.service(&service, &mut text)?;
        sections.push(text);
    }
    Ok(sections.join("\n"))
}

fn imports_of(proto: &FileDescriptorProto) -> String {
    let mut text = String::new();
    for (index, name) in proto.dependency.iter().enumerate() {
        let index = i32::try_from(index).unwrap_or(i32::MAX);
        let kind = if proto.public_dependency.contains(&index) {
            "public "
        } else if proto.weak_dependency.contains(&index) {
            "weak "
        } else {
            ""
        };
        put!(text, "import {kind}\"{}\";\n", escaped(name));
    }
    text
}

struct Printer {
    package: String,
    /// The messages the printing is inside, outermost first.
    enclosing: Vec<MessageDescriptor>,
}

fn pad(depth: usize) -> String {
    INDENT.repeat(depth)
}

impl Printer {
    fn message(
        &mut self,
        message: &MessageDescriptor,
        depth: usize,
        into: &mut String,
    ) -> Result<(), RenderError> {
        if message.extension_ranges().next().is_some() {
            return unsupported("extension ranges");
        }
        if message.extensions().next().is_some() {
            return unsupported("extensions");
        }
        self.enclosing.push(message.clone());
        let body = self.message_body(message, depth + 1);
        self.enclosing.pop();
        let body = body?;
        let indent = pad(depth);
        if body.is_empty() {
            put!(into, "{indent}message {} {{}}\n", message.name());
        } else {
            put!(
                into,
                "{indent}message {} {{\n{body}{indent}}}\n",
                message.name()
            );
        }
        Ok(())
    }

    fn message_body(
        &mut self,
        message: &MessageDescriptor,
        depth: usize,
    ) -> Result<String, RenderError> {
        let mut blocks: Vec<String> = Vec::new();
        let mut options = String::new();
        Self::options(&message.options(), depth, &mut options)?;
        if !options.is_empty() {
            blocks.push(options);
        }
        let mut fields = String::new();
        let mut printed_oneofs: Vec<String> = Vec::new();
        for field in message.fields() {
            match field
                .containing_oneof()
                .filter(|oneof| !oneof.is_synthetic())
            {
                Some(oneof) => {
                    if printed_oneofs.iter().any(|name| name == oneof.name()) {
                        continue;
                    }
                    printed_oneofs.push(oneof.name().to_owned());
                    put!(fields, "{}oneof {} {{\n", pad(depth), oneof.name());
                    for member in oneof.fields() {
                        self.field(&member, depth + 1, true, &mut fields)?;
                    }
                    put!(fields, "{}}}\n", pad(depth));
                }
                None => self.field(&field, depth, false, &mut fields)?,
            }
        }
        if !fields.is_empty() {
            blocks.push(fields);
        }
        let reserved = reserved_of(message, depth);
        if !reserved.is_empty() {
            blocks.push(reserved);
        }
        for nested in message
            .child_messages()
            .filter(|nested| !nested.is_map_entry())
        {
            let mut text = String::new();
            self.message(&nested, depth - 1 + 1, &mut text)?;
            blocks.push(text);
        }
        for nested in message.child_enums() {
            let mut text = String::new();
            Self::enumeration(&nested, depth, &mut text)?;
            blocks.push(text);
        }
        Ok(blocks.join("\n"))
    }

    fn field(
        &mut self,
        field: &FieldDescriptor,
        depth: usize,
        in_oneof: bool,
        into: &mut String,
    ) -> Result<(), RenderError> {
        if field.is_group() {
            return unsupported("a group");
        }
        if field.field_descriptor_proto().default_value.is_some() {
            return unsupported("a default value");
        }
        let proto = field.field_descriptor_proto();
        let label = if in_oneof || field.is_map() {
            ""
        } else if proto.proto3_optional() {
            "optional "
        } else {
            match field.cardinality() {
                Cardinality::Repeated => "repeated ",
                Cardinality::Required => "required ",
                Cardinality::Optional if field.parent_file().syntax() == Syntax::Proto2 => {
                    "optional "
                }
                Cardinality::Optional => "",
            }
        };
        let kind = if field.is_map() {
            self.map_type(field)?
        } else {
            self.kind_name(&field.kind())
        };
        let mut inline: Vec<String> = Vec::new();
        if field.json_name() != default_json_name(field.name()) {
            inline.push(format!("json_name = \"{}\"", escaped(field.json_name())));
        }
        inline.extend(Self::inline_options(&field.options())?);
        let options = if inline.is_empty() {
            String::new()
        } else {
            format!(" [{}]", inline.join(", "))
        };
        put!(
            into,
            "{}{label}{kind} {} = {}{options};\n",
            pad(depth),
            field.name(),
            field.number()
        );
        Ok(())
    }

    fn map_type(&self, field: &FieldDescriptor) -> Result<String, RenderError> {
        let Kind::Message(entry) = field.kind() else {
            return unsupported("a map that is not a message entry");
        };
        let (Some(key), Some(value)) = (entry.get_field(1), entry.get_field(2)) else {
            return unsupported("a map entry without a key or a value");
        };
        Ok(format!(
            "map<{}, {}>",
            self.kind_name(&key.kind()),
            self.kind_name(&value.kind())
        ))
    }

    fn kind_name(&self, kind: &Kind) -> String {
        match kind {
            Kind::Double => "double".to_owned(),
            Kind::Float => "float".to_owned(),
            Kind::Int32 => "int32".to_owned(),
            Kind::Int64 => "int64".to_owned(),
            Kind::Uint32 => "uint32".to_owned(),
            Kind::Uint64 => "uint64".to_owned(),
            Kind::Sint32 => "sint32".to_owned(),
            Kind::Sint64 => "sint64".to_owned(),
            Kind::Fixed32 => "fixed32".to_owned(),
            Kind::Fixed64 => "fixed64".to_owned(),
            Kind::Sfixed32 => "sfixed32".to_owned(),
            Kind::Sfixed64 => "sfixed64".to_owned(),
            Kind::Bool => "bool".to_owned(),
            Kind::String => "string".to_owned(),
            Kind::Bytes => "bytes".to_owned(),
            Kind::Message(message) => self.type_name(message.full_name()),
            Kind::Enum(enumeration) => self.type_name(enumeration.full_name()),
        }
    }

    /// `full_name` as the file under print may write it: by its path in the package where no enclosing message
    /// declares the name its path starts with, and in full otherwise.
    fn type_name(&self, full_name: &str) -> String {
        let relative = if self.package.is_empty() {
            Some(full_name)
        } else {
            full_name
                .strip_prefix(self.package.as_str())
                .and_then(|rest| rest.strip_prefix('.'))
        };
        let Some(relative) = relative else {
            return format!(".{full_name}");
        };
        let first = relative.split('.').next().unwrap_or(relative);
        if self
            .enclosing
            .iter()
            .any(|message| declares(message, first))
        {
            format!(".{full_name}")
        } else {
            relative.to_owned()
        }
    }

    fn enumeration(
        enumeration: &EnumDescriptor,
        depth: usize,
        into: &mut String,
    ) -> Result<(), RenderError> {
        let indent = pad(depth);
        let mut blocks: Vec<String> = Vec::new();
        let mut options = String::new();
        Self::options(&enumeration.options(), depth + 1, &mut options)?;
        if !options.is_empty() {
            blocks.push(options);
        }
        let mut values = String::new();
        let declared = enumeration.enum_descriptor_proto();
        for value in declared
            .value
            .iter()
            .filter_map(|value| enumeration.get_value_by_name(value.name()))
        {
            let inline = Self::inline_options(&value.options())?;
            let options = if inline.is_empty() {
                String::new()
            } else {
                format!(" [{}]", inline.join(", "))
            };
            put!(
                values,
                "{}{} = {}{options};\n",
                pad(depth + 1),
                value.name(),
                value.number()
            );
        }
        blocks.push(values);
        let mut reserved = String::new();
        let ranges: Vec<String> = enumeration
            .reserved_ranges()
            .map(|range| {
                let (start, end) = (*range.start(), *range.end());
                if end == i32::MAX {
                    format!("{start} to max")
                } else if start == end {
                    start.to_string()
                } else {
                    format!("{start} to {end}")
                }
            })
            .collect();
        if !ranges.is_empty() {
            put!(
                reserved,
                "{}reserved {};\n",
                pad(depth + 1),
                ranges.join(", ")
            );
        }
        let names: Vec<String> = enumeration
            .reserved_names()
            .map(|name| format!("\"{}\"", escaped(name)))
            .collect();
        if !names.is_empty() {
            put!(
                reserved,
                "{}reserved {};\n",
                pad(depth + 1),
                names.join(", ")
            );
        }
        if !reserved.is_empty() {
            blocks.push(reserved);
        }
        put!(
            into,
            "{indent}enum {} {{\n{}{indent}}}\n",
            enumeration.name(),
            blocks.join("\n")
        );
        Ok(())
    }

    fn service(
        &mut self,
        service: &ServiceDescriptor,
        into: &mut String,
    ) -> Result<(), RenderError> {
        let mut blocks: Vec<String> = Vec::new();
        let mut options = String::new();
        Self::options(&service.options(), 1, &mut options)?;
        if !options.is_empty() {
            blocks.push(options);
        }
        for method in service.methods() {
            let mut text = String::new();
            let stream = |streaming: bool| if streaming { "stream " } else { "" };
            put!(
                text,
                "{}rpc {}({}{}) returns ({}{})",
                pad(1),
                method.name(),
                stream(method.is_client_streaming()),
                self.type_name(method.input().full_name()),
                stream(method.is_server_streaming()),
                self.type_name(method.output().full_name()),
            );
            let mut options = String::new();
            Self::options(&method.options(), 2, &mut options)?;
            if options.is_empty() {
                text.push_str(";\n");
            } else {
                put!(text, " {{\n{options}{}}}\n", pad(1));
            }
            blocks.push(text);
        }
        put!(
            into,
            "service {} {{\n{}}}\n",
            service.name(),
            blocks.join("\n")
        );
        Ok(())
    }

    /// Every option set on `options` as an `option` statement at `depth`.
    fn options(
        options: &DynamicMessage,
        depth: usize,
        into: &mut String,
    ) -> Result<(), RenderError> {
        check_known(options)?;
        for entry in entries(options) {
            for single in elements(entry.value) {
                let rendered = option_value(&entry, single, depth, false)?;
                put!(
                    into,
                    "{}option {} = {rendered};\n",
                    pad(depth),
                    entry.option_name()
                );
            }
        }
        Ok(())
    }

    /// Every option set on `options` as `name = value`, for the brackets after a field or an enum value.
    fn inline_options(options: &DynamicMessage) -> Result<Vec<String>, RenderError> {
        check_known(options)?;
        let mut found = Vec::new();
        for entry in entries(options) {
            for single in elements(entry.value) {
                found.push(format!(
                    "{} = {}",
                    entry.option_name(),
                    option_value(&entry, single, 0, true)?
                ));
            }
        }
        Ok(found)
    }
}

fn option_value(
    entry: &Entry<'_>,
    value: &Value,
    depth: usize,
    inline: bool,
) -> Result<String, RenderError> {
    if let Value::Message(message) = value {
        let mut text = String::new();
        literal(message, depth + 1, inline, &mut text)?;
        Ok(if inline {
            format!("{{{text} }}")
        } else {
            format!("{{\n{text}{}}}", pad(depth))
        })
    } else {
        scalar_text(&entry.kind, value)
    }
}

/// A field set on an option message, whether the message declares it or an extension does.
struct Entry<'a> {
    name: String,
    full_name: String,
    extension: bool,
    number: u32,
    kind: Kind,
    value: &'a Value,
}

impl Entry<'_> {
    /// How an `option` statement names it.
    fn option_name(&self) -> String {
        if self.extension {
            format!("({})", self.full_name)
        } else {
            self.name.clone()
        }
    }

    /// How a message literal names it.
    fn literal_name(&self) -> String {
        if self.extension {
            format!("[{}]", self.full_name)
        } else {
            self.name.clone()
        }
    }
}

/// Every field set on `message`, by number.
fn entries(message: &DynamicMessage) -> Vec<Entry<'_>> {
    let declared = message.fields().map(|(field, value)| Entry {
        name: field.name().to_owned(),
        full_name: field.full_name().to_owned(),
        extension: false,
        number: field.number(),
        kind: field.kind(),
        value,
    });
    let extended = message.extensions().map(|(extension, value)| Entry {
        name: extension.name().to_owned(),
        full_name: extension.full_name().to_owned(),
        extension: true,
        number: extension.number(),
        kind: extension.kind(),
        value,
    });
    let mut all: Vec<Entry<'_>> = declared.chain(extended).collect();
    all.sort_by_key(|entry| entry.number);
    all
}

fn check_known(message: &DynamicMessage) -> Result<(), RenderError> {
    if message.unknown_fields().next().is_some() {
        return unsupported("an option the pool does not define");
    }
    Ok(())
}

/// The values of a field one at a time: a list is its elements.
fn elements(value: &Value) -> Vec<&Value> {
    if let Value::List(items) = value {
        items.iter().collect()
    } else {
        vec![value]
    }
}

/// Whether `value` is neither a message, a list nor a map.
fn is_scalar(value: &Value) -> bool {
    match value {
        Value::Bool(_)
        | Value::I32(_)
        | Value::I64(_)
        | Value::U32(_)
        | Value::U64(_)
        | Value::F32(_)
        | Value::F64(_)
        | Value::String(_)
        | Value::Bytes(_)
        | Value::EnumNumber(_) => true,
        Value::Message(_) | Value::List(_) | Value::Map(_) => false,
    }
}

/// The fields of a message option in text format, one per line at `depth` or all on one line.
fn literal(
    message: &DynamicMessage,
    depth: usize,
    inline: bool,
    into: &mut String,
) -> Result<(), RenderError> {
    check_known(message)?;
    for entry in entries(message) {
        let name = entry.literal_name();
        let line_start = if inline { " ".to_owned() } else { pad(depth) };
        if matches!(entry.value, Value::Map(_)) {
            return unsupported("a map in an option");
        }
        let scalars_only = if let Value::List(items) = entry.value {
            items.iter().all(is_scalar)
        } else {
            is_scalar(entry.value)
        };
        if scalars_only {
            let body = if let Value::List(items) = entry.value {
                let rendered: Result<Vec<String>, RenderError> = items
                    .iter()
                    .map(|item| scalar_text(&entry.kind, item))
                    .collect();
                format!("[{}]", rendered?.join(", "))
            } else {
                scalar_text(&entry.kind, entry.value)?
            };
            put!(into, "{line_start}{name}: {body}");
            if !inline {
                into.push('\n');
            }
            continue;
        }
        for item in elements(entry.value) {
            let Value::Message(nested) = item else {
                return unsupported("a list that mixes messages and scalars");
            };
            let mut inner = String::new();
            literal(nested, depth + 1, inline, &mut inner)?;
            if inline {
                put!(into, "{line_start}{name}: {{{inner} }}");
            } else {
                put!(into, "{line_start}{name}: {{\n{inner}{}}}\n", pad(depth));
            }
        }
    }
    Ok(())
}

fn scalar_text(kind: &Kind, value: &Value) -> Result<String, RenderError> {
    Ok(match value {
        Value::Bool(flag) => flag.to_string(),
        Value::I32(number) => number.to_string(),
        Value::I64(number) => number.to_string(),
        Value::U32(number) => number.to_string(),
        Value::U64(number) => number.to_string(),
        Value::F32(number) => float_text(f64::from(*number), &format!("{number:?}")),
        Value::F64(number) => float_text(*number, &format!("{number:?}")),
        Value::String(text) => format!("\"{}\"", escaped(text)),
        Value::Bytes(bytes) => format!("\"{}\"", escaped_bytes(bytes)),
        Value::EnumNumber(number) => {
            if let Kind::Enum(enumeration) = kind {
                enumeration
                    .get_value(*number)
                    .map_or_else(|| number.to_string(), |value| value.name().to_owned())
            } else {
                number.to_string()
            }
        }
        Value::Message(_) | Value::List(_) | Value::Map(_) => {
            return unsupported("a nested value where a scalar is expected");
        }
    })
}

fn float_text(number: f64, debug: &str) -> String {
    if number.is_nan() {
        "nan".to_owned()
    } else if number.is_infinite() {
        if number > 0.0 { "inf" } else { "-inf" }.to_owned()
    } else {
        debug.to_owned()
    }
}

fn declares(message: &MessageDescriptor, name: &str) -> bool {
    message.child_messages().any(|nested| nested.name() == name)
        || message.child_enums().any(|nested| nested.name() == name)
        || message.fields().any(|field| field.name() == name)
        || message.oneofs().any(|oneof| oneof.name() == name)
}

fn reserved_of(message: &MessageDescriptor, depth: usize) -> String {
    let mut text = String::new();
    let ranges: Vec<String> = message
        .reserved_ranges()
        .map(|range| {
            let last = range.end - 1;
            if last == MAX_FIELD_NUMBER {
                format!("{} to max", range.start)
            } else if range.start == last {
                range.start.to_string()
            } else {
                format!("{} to {last}", range.start)
            }
        })
        .collect();
    if !ranges.is_empty() {
        put!(text, "{}reserved {};\n", pad(depth), ranges.join(", "));
    }
    let names: Vec<String> = message
        .reserved_names()
        .map(|name| format!("\"{}\"", escaped(name)))
        .collect();
    if !names.is_empty() {
        put!(text, "{}reserved {};\n", pad(depth), names.join(", "));
    }
    text
}

/// The JSON name protoc gives a field that names none: the underscores gone and the letter after each capital.
fn default_json_name(name: &str) -> String {
    let mut json = String::with_capacity(name.len());
    let mut capitalise = false;
    for character in name.chars() {
        if character == '_' {
            capitalise = true;
        } else if capitalise {
            json.extend(character.to_uppercase());
            capitalise = false;
        } else {
            json.push(character);
        }
    }
    json
}

/// `text` as the inside of a string literal.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if control.is_control() => {
                let mut buffer = [0_u8; 4];
                for byte in control.encode_utf8(&mut buffer).bytes() {
                    put!(out, "\\x{byte:02x}");
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn escaped_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(char::from(byte)),
            other => {
                put!(out, "\\x{other:02x}");
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "render_test.rs"]
mod render_test;
