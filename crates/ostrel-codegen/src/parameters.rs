//! The parameters one `protoc-gen-ostrel` invocation carries: the `name=value` pairs of
//! `--ostrel_out=lang=rust,rust_messages_path=crate::pb:gen/` or of a `buf` plugin's `opt`.

use std::str::FromStr;

pub const LANG: &str = "lang";
pub const RUST_MESSAGES_PATH: &str = "rust_messages_path";
pub const JAVA_PACKAGE: &str = "java_package";
pub const TS_IMPORT_EXTENSION: &str = "ts_import_extension";
pub const PYTHON_PACKAGE: &str = "python_package";

/// The parameters that belong to one language, which no other language's invocation may carry.
const LANGUAGE_PARAMETERS: [(&str, Language); 4] = [
    (RUST_MESSAGES_PATH, Language::Rust),
    (JAVA_PACKAGE, Language::Java),
    (TS_IMPORT_EXTENSION, Language::TypeScript),
    (PYTHON_PACKAGE, Language::Python),
];

/// A language a generator writes stubs in. Only [`Language::Rust`] has one in this release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Java,
    TypeScript,
    Python,
}

impl Language {
    /// The spelling of the language in `lang=`, which is the one place it is written.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Java => "java",
            Self::TypeScript => "ts",
            Self::Python => "python",
        }
    }

    const ALL: [Self; 4] = [Self::Rust, Self::Java, Self::TypeScript, Self::Python];
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "`{value}` is no language of protoc-gen-ostrel; expected one of {}",
    languages()
)]
pub struct UnknownLanguage {
    value: String,
}

impl FromStr for Language {
    type Err = UnknownLanguage;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|language| language.as_str() == value)
            .ok_or_else(|| UnknownLanguage {
                value: value.to_owned(),
            })
    }
}

fn languages() -> String {
    Language::ALL
        .map(|language| format!("`{}`", language.as_str()))
        .join(", ")
}

/// The Rust path the message generator put a contract's message types under, through which a stub names
/// its request, response and declared-error types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagesPath(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MessagesPathError {
    #[error("it is empty")]
    Empty,
    #[error("it has an empty segment between two `::`")]
    EmptySegment,
    #[error("its segment `{segment}` is no Rust identifier")]
    NotAnIdentifier { segment: String },
}

impl MessagesPath {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for MessagesPath {
    type Err = MessagesPathError;

    fn from_str(path: &str) -> Result<Self, Self::Err> {
        if path.is_empty() {
            return Err(MessagesPathError::Empty);
        }
        for segment in path.split("::") {
            if segment.is_empty() {
                return Err(MessagesPathError::EmptySegment);
            }
            if !is_rust_identifier(segment) {
                return Err(MessagesPathError::NotAnIdentifier {
                    segment: segment.to_owned(),
                });
            }
        }
        Ok(Self(path.to_owned()))
    }
}

fn is_rust_identifier(segment: &str) -> bool {
    let mut characters = segment.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// What a `lang=rust` invocation needs beyond the request itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustStubParameters {
    messages_path: MessagesPath,
}

impl RustStubParameters {
    pub fn messages_path(&self) -> &MessagesPath {
        &self.messages_path
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParameterError {
    #[error("the parameter `{parameter}` is required")]
    Missing { parameter: &'static str },
    #[error("`{parameter}` is no parameter of protoc-gen-ostrel")]
    Unknown { parameter: String },
    #[error("the parameter `{parameter}` is given more than once")]
    Repeated { parameter: &'static str },
    #[error("`{entry}` is no `name=value` parameter")]
    Malformed { entry: String },
    #[error(transparent)]
    Language(#[from] UnknownLanguage),
    #[error("this release of protoc-gen-ostrel generates no `{}` stubs", language.as_str())]
    Unsupported { language: Language },
    #[error("the parameter `{parameter}` belongs to `lang={}`", language.as_str())]
    Foreign {
        parameter: &'static str,
        language: Language,
    },
    #[error("the parameter `{RUST_MESSAGES_PATH}` is a Rust path: {0}")]
    MessagesPath(#[source] MessagesPathError),
}

impl FromStr for RustStubParameters {
    type Err = ParameterError;

    fn from_str(parameter: &str) -> Result<Self, Self::Err> {
        let entries = entries(parameter)?;
        foreign_parameter(&entries, language_of(&entries)?)?;
        let messages_path = value_of(&entries, RUST_MESSAGES_PATH)
            .ok_or(ParameterError::Missing {
                parameter: RUST_MESSAGES_PATH,
            })?
            .parse()
            .map_err(ParameterError::MessagesPath)?;
        Ok(Self { messages_path })
    }
}

/// The `name=value` pairs of a parameter string, each name one this plugin knows and none of them twice.
fn entries(parameter: &str) -> Result<Vec<(&'static str, &str)>, ParameterError> {
    let mut entries: Vec<(&'static str, &str)> = Vec::new();
    if parameter.is_empty() {
        return Ok(entries);
    }
    for entry in parameter.split(',') {
        let (name, value) = entry
            .split_once('=')
            .filter(|(name, _)| !name.is_empty())
            .ok_or_else(|| ParameterError::Malformed {
                entry: entry.to_owned(),
            })?;
        let name = known_parameter(name).ok_or_else(|| ParameterError::Unknown {
            parameter: name.to_owned(),
        })?;
        if entries.iter().any(|(known, _)| *known == name) {
            return Err(ParameterError::Repeated { parameter: name });
        }
        entries.push((name, value));
    }
    Ok(entries)
}

fn known_parameter(name: &str) -> Option<&'static str> {
    if name == LANG {
        return Some(LANG);
    }
    LANGUAGE_PARAMETERS
        .into_iter()
        .find(|(parameter, _)| *parameter == name)
        .map(|(parameter, _)| parameter)
}

fn value_of<'v>(entries: &[(&'static str, &'v str)], parameter: &str) -> Option<&'v str> {
    entries
        .iter()
        .find(|(name, _)| *name == parameter)
        .map(|(_, value)| *value)
}

/// The language the invocation asks for, which this release must have a generator for.
fn language_of(entries: &[(&'static str, &str)]) -> Result<Language, ParameterError> {
    let language: Language = value_of(entries, LANG)
        .ok_or(ParameterError::Missing { parameter: LANG })?
        .parse()?;
    if language == Language::Rust {
        return Ok(language);
    }
    Err(ParameterError::Unsupported { language })
}

fn foreign_parameter(
    entries: &[(&'static str, &str)],
    language: Language,
) -> Result<(), ParameterError> {
    LANGUAGE_PARAMETERS
        .into_iter()
        .filter(|(_, owner)| *owner != language)
        .find(|(parameter, _)| value_of(entries, parameter).is_some())
        .map_or(Ok(()), |(parameter, owner)| {
            Err(ParameterError::Foreign {
                parameter,
                language: owner,
            })
        })
}

#[cfg(test)]
#[path = "parameters_test.rs"]
mod parameters_test;
