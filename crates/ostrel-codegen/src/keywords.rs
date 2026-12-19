//! The words each language reserves, which no name a stub generates may be.

/// The reserved words and literals of Java (JLS 3.9 and 3.10), the underscore, and `yield`, a restricted
/// identifier that no method can be called by without a qualifier.
pub(crate) const JAVA: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "true",
    "try",
    "void",
    "volatile",
    "while",
    "yield",
    "_",
];

/// The methods every Java object has, which a method of a stub may neither override nor hide.
pub(crate) const JAVA_OBJECT_MEMBERS: &[&str] = &[
    "clone",
    "equals",
    "finalize",
    "getClass",
    "hashCode",
    "notify",
    "notifyAll",
    "toString",
    "wait",
];

/// The keywords of Python 3.11, and the three constants that are keywords.
pub(crate) const PYTHON: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

/// Whether `word` is a reserved word of Java.
pub(crate) fn is_java_keyword(word: &str) -> bool {
    JAVA.contains(&word)
}

/// Whether `word` is a keyword of Python.
pub(crate) fn is_python_keyword(word: &str) -> bool {
    PYTHON.contains(&word)
}

/// What a member of a TypeScript class may not be named: `constructor` is the class's own.
pub(crate) const TYPESCRIPT_KEYWORDS: &[&str] = &["constructor"];

/// The member name that would make a client a promise to whatever returns it from an async function,
/// and the globals a stub's own names would shadow in its module.
pub(crate) const TYPESCRIPT_MEMBERS: &[&str] = &["then"];
