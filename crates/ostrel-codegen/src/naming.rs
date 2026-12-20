//! The check every emitter makes before it writes a line: the names a contract's elements turn into are
//! legal in the language, are not names the stub already uses, and are each one element's.
//!
//! A contract that fails it is refused as the Rust emitter refuses one, so a stub only ever holds code that
//! compiles.

use std::collections::BTreeMap;

use ostrel_gateway_proto::identifiers::OpId;

use crate::contract::MessageType;
use crate::parameters::Language;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NameError {
    #[error(
        "`{first}` and `{second}` both generate the {} item `{name}`",
        language.display_name()
    )]
    Clash {
        language: Language,
        name: String,
        first: String,
        second: String,
    },
    #[error(
        "`{element}` generates the {} identifier `{name}`, which is a keyword of {}",
        language.display_name(),
        language.display_name()
    )]
    Keyword {
        language: Language,
        name: String,
        element: String,
    },
    #[error(
        "`{element}` generates the {} name `{name}`, which is no identifier of {}",
        language.display_name(),
        language.display_name()
    )]
    NotAnIdentifier {
        language: Language,
        name: String,
        element: String,
    },
    #[error(
        "`{element}` generates the {} item `{name}`, which every stub of this plugin already uses",
        language.display_name()
    )]
    Reserved {
        language: Language,
        name: String,
        element: String,
    },
    #[error(
        "`{element}` is reached through a package whose first segment `{name}` is also a name every {} stub declares, which would hide the package",
        language.display_name()
    )]
    Obscured {
        language: Language,
        name: String,
        element: String,
    },
    #[error("`{op}` declares `{first}` and `{second}`, which both become the variant `{variant}`")]
    ClashingVariants {
        op: String,
        first: String,
        second: String,
        variant: String,
    },
}

/// The names one scope of a generated file holds — the members of a class, the types of a file — and what
/// each was generated for.
#[derive(Debug)]
pub(crate) struct Scope {
    language: Language,
    keywords: &'static [&'static str],
    reserved: &'static [&'static str],
    taken: BTreeMap<String, String>,
}

impl Scope {
    pub(crate) fn new(
        language: Language,
        keywords: &'static [&'static str],
        reserved: &'static [&'static str],
    ) -> Self {
        Self {
            language,
            keywords,
            reserved,
            taken: BTreeMap::new(),
        }
    }

    /// Takes `name` for `element`, which no keyword, no name the stub uses and no earlier element holds.
    pub(crate) fn claim(
        &mut self,
        name: impl Into<String>,
        element: &str,
    ) -> Result<(), NameError> {
        let name = name.into();
        if self.keywords.contains(&name.as_str()) {
            return Err(NameError::Keyword {
                language: self.language,
                name,
                element: element.to_owned(),
            });
        }
        if self.reserved.contains(&name.as_str()) {
            return Err(NameError::Reserved {
                language: self.language,
                name,
                element: element.to_owned(),
            });
        }
        if let Some(first) = self.taken.get(&name) {
            return Err(NameError::Clash {
                language: self.language,
                name,
                first: first.clone(),
                second: element.to_owned(),
            });
        }
        self.taken.insert(name, element.to_owned());
        Ok(())
    }
}

/// Refuses an op whose declared errors turn into one variant twice.
pub(crate) fn check_variants(
    op: &OpId,
    declared: &[MessageType],
    variant_of: impl Fn(&MessageType) -> String,
) -> Result<(), NameError> {
    let mut variants: Vec<(String, &str)> = Vec::new();
    for error in declared {
        let variant = variant_of(error);
        if let Some((_, first)) = variants.iter().find(|(taken, _)| *taken == variant) {
            return Err(NameError::ClashingVariants {
                op: op.to_string(),
                first: (*first).to_owned(),
                second: error.full_name().to_owned(),
                variant,
            });
        }
        variants.push((variant, error.full_name()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "naming_test.rs"]
mod naming_test;
