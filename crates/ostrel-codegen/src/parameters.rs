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

/// A language a generator writes stubs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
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

    /// The name of the language as the people who write it spell it, which the refusals of a stub use.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Java => "Java",
            Self::TypeScript => "TypeScript",
            Self::Python => "Python",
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
#[non_exhaustive]
pub enum MessagesPathError {
    #[error("it is empty")]
    Empty,
    #[error("it has an empty segment between two `::`")]
    EmptySegment,
    #[error("its segment `{segment}` is no Rust identifier")]
    NotAnIdentifier { segment: String },
}

impl MessagesPath {
    /// The module the stub is itself written into, as when `prost` generates the messages beside it.
    pub fn this_module() -> Self {
        Self("self".to_owned())
    }

    pub fn is_this_module(&self) -> bool {
        self.0 == "self"
    }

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

/// A dotted Java package: the package the stubs of a contract are in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaPackage(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum JavaPackageError {
    #[error("it is empty")]
    Empty,
    #[error("it has an empty segment between two `.`")]
    EmptySegment,
    #[error("its segment `{segment}` is no Java identifier")]
    NotAnIdentifier { segment: String },
    #[error("its segment `{segment}` is a Java keyword")]
    Keyword { segment: String },
}

impl JavaPackage {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for JavaPackage {
    type Err = JavaPackageError;

    fn from_str(package: &str) -> Result<Self, Self::Err> {
        if package.is_empty() {
            return Err(JavaPackageError::Empty);
        }
        for segment in package.split('.') {
            if segment.is_empty() {
                return Err(JavaPackageError::EmptySegment);
            }
            if !is_identifier(segment, |character| character == '$') {
                return Err(JavaPackageError::NotAnIdentifier {
                    segment: segment.to_owned(),
                });
            }
            if crate::keywords::is_java_keyword(segment) {
                return Err(JavaPackageError::Keyword {
                    segment: segment.to_owned(),
                });
            }
        }
        Ok(Self(package.to_owned()))
    }
}

/// What a `lang=java` invocation carries: the package of the stubs, which is the `java_package` option of
/// the contract's file when the invocation names none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaStubParameters {
    package: Option<JavaPackage>,
}

impl JavaStubParameters {
    pub fn package(&self) -> Option<&JavaPackage> {
        self.package.as_ref()
    }
}

/// How a TypeScript stub ends the module names it imports the message modules by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TsImportExtension {
    /// `./orders_pb.js`, which Node's ES modules and `tsc`'s `nodenext` resolution read.
    Js,
    /// `./orders_pb`, which a bundler resolves.
    None,
}

impl TsImportExtension {
    /// What follows the module name in an import.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Js => ".js",
            Self::None => "",
        }
    }
}

/// What a `lang=ts` invocation carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsStubParameters {
    import_extension: TsImportExtension,
}

impl TsStubParameters {
    pub fn import_extension(&self) -> TsImportExtension {
        self.import_extension
    }
}

/// A dotted Python package the message modules of the official generator are placed under, as a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonPackage(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PythonPackageError {
    #[error("it is empty")]
    Empty,
    #[error("it has an empty segment between two `.`")]
    EmptySegment,
    #[error("its segment `{segment}` is no Python identifier")]
    NotAnIdentifier { segment: String },
    #[error("its segment `{segment}` is a Python keyword")]
    Keyword { segment: String },
}

impl PythonPackage {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for PythonPackage {
    type Err = PythonPackageError;

    fn from_str(package: &str) -> Result<Self, Self::Err> {
        if package.is_empty() {
            return Err(PythonPackageError::Empty);
        }
        for segment in package.split('.') {
            if segment.is_empty() {
                return Err(PythonPackageError::EmptySegment);
            }
            if !is_identifier(segment, |_| false) {
                return Err(PythonPackageError::NotAnIdentifier {
                    segment: segment.to_owned(),
                });
            }
            if crate::keywords::is_python_keyword(segment) {
                return Err(PythonPackageError::Keyword {
                    segment: segment.to_owned(),
                });
            }
        }
        Ok(Self(package.to_owned()))
    }
}

/// What a `lang=python` invocation carries: the package the message modules are placed under, if any. Without
/// one, a module is imported by the path of its proto file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonStubParameters {
    package: Option<PythonPackage>,
}

impl PythonStubParameters {
    pub fn package(&self) -> Option<&PythonPackage> {
        self.package.as_ref()
    }
}

/// The parameters of one invocation, of the language it asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StubParameters {
    Rust(RustStubParameters),
    Java(JavaStubParameters),
    TypeScript(TsStubParameters),
    Python(PythonStubParameters),
}

impl StubParameters {
    pub fn language(&self) -> Language {
        match self {
            Self::Rust(_) => Language::Rust,
            Self::Java(_) => Language::Java,
            Self::TypeScript(_) => Language::TypeScript,
            Self::Python(_) => Language::Python,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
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
    #[error("the parameter `lang` is `{}`, which is no `{}` invocation", given.as_str(), expected.as_str())]
    WrongLanguage { expected: Language, given: Language },
    #[error("the parameter `{parameter}` belongs to `lang={}`", language.as_str())]
    Foreign {
        parameter: &'static str,
        language: Language,
    },
    #[error("the parameter `{RUST_MESSAGES_PATH}` is a Rust path: {0}")]
    MessagesPath(#[source] MessagesPathError),
    #[error("the parameter `{JAVA_PACKAGE}` is a Java package: {0}")]
    JavaPackage(#[source] JavaPackageError),
    #[error("the parameter `{TS_IMPORT_EXTENSION}` is `{value}`; expected `.js` or `none`")]
    TsImportExtension { value: String },
    #[error("the parameter `{PYTHON_PACKAGE}` is a Python package: {0}")]
    PythonPackage(#[source] PythonPackageError),
}

impl FromStr for StubParameters {
    type Err = ParameterError;

    fn from_str(parameter: &str) -> Result<Self, Self::Err> {
        let entries = entries(parameter)?;
        let language = language_of(&entries)?;
        foreign_parameter(&entries, language)?;
        Ok(match language {
            Language::Rust => Self::Rust(RustStubParameters {
                messages_path: value_of(&entries, RUST_MESSAGES_PATH)
                    .ok_or(ParameterError::Missing {
                        parameter: RUST_MESSAGES_PATH,
                    })?
                    .parse()
                    .map_err(ParameterError::MessagesPath)?,
            }),
            Language::Java => Self::Java(JavaStubParameters {
                package: value_of(&entries, JAVA_PACKAGE)
                    .map(str::parse)
                    .transpose()
                    .map_err(ParameterError::JavaPackage)?,
            }),
            Language::TypeScript => Self::TypeScript(TsStubParameters {
                import_extension: match value_of(&entries, TS_IMPORT_EXTENSION) {
                    None | Some(".js") => TsImportExtension::Js,
                    Some("none") => TsImportExtension::None,
                    Some(value) => {
                        return Err(ParameterError::TsImportExtension {
                            value: value.to_owned(),
                        });
                    }
                },
            }),
            Language::Python => Self::Python(PythonStubParameters {
                package: value_of(&entries, PYTHON_PACKAGE)
                    .map(str::parse)
                    .transpose()
                    .map_err(ParameterError::PythonPackage)?,
            }),
        })
    }
}

macro_rules! typed_parameters {
    ($parameters:ident, $variant:ident, $language:expr) => {
        impl FromStr for $parameters {
            type Err = ParameterError;

            fn from_str(parameter: &str) -> Result<Self, Self::Err> {
                match parameter.parse::<StubParameters>()? {
                    StubParameters::$variant(parameters) => Ok(parameters),
                    other => Err(ParameterError::WrongLanguage {
                        expected: $language,
                        given: other.language(),
                    }),
                }
            }
        }
    };
}

typed_parameters!(RustStubParameters, Rust, Language::Rust);
typed_parameters!(JavaStubParameters, Java, Language::Java);
typed_parameters!(TsStubParameters, TypeScript, Language::TypeScript);
typed_parameters!(PythonStubParameters, Python, Language::Python);

pub(crate) fn is_identifier(segment: &str, extra: impl Fn(char) -> bool) -> bool {
    let mut characters = segment.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_' || extra(first))
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || extra(character)
        })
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

/// The language the invocation asks for.
fn language_of(entries: &[(&'static str, &str)]) -> Result<Language, ParameterError> {
    Ok(value_of(entries, LANG)
        .ok_or(ParameterError::Missing { parameter: LANG })?
        .parse()?)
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
