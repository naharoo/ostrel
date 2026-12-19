use std::fmt;
use std::str::FromStr;

/// The name of a group: 1 to 63 bytes of `[a-z0-9._-]`, starting with `[a-z0-9]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupName(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GroupNameError {
    #[error("group name is empty")]
    Empty,
    #[error("group name is {length} bytes long, longer than {MAX_LENGTH}")]
    TooLong { length: usize },
    #[error("group name must start with a lowercase ASCII letter or digit, found {character:?}")]
    InvalidFirstCharacter { character: char },
    #[error(
        "group name may contain only lowercase ASCII letters, digits, `.`, `_` and `-`, found {character:?} at byte {position}"
    )]
    InvalidCharacter { character: char, position: usize },
}

const MAX_LENGTH: usize = 63;

impl GroupName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for GroupName {
    type Err = GroupNameError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut characters = text.char_indices();
        let Some((_, first)) = characters.next() else {
            return Err(GroupNameError::Empty);
        };
        if text.len() > MAX_LENGTH {
            return Err(GroupNameError::TooLong { length: text.len() });
        }
        if !is_first_character(first) {
            return Err(GroupNameError::InvalidFirstCharacter { character: first });
        }
        if let Some((position, character)) =
            characters.find(|&(_, character)| !is_later_character(character))
        {
            return Err(GroupNameError::InvalidCharacter {
                character,
                position,
            });
        }
        Ok(Self(text.to_owned()))
    }
}

impl TryFrom<&str> for GroupName {
    type Error = GroupNameError;

    fn try_from(text: &str) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for GroupName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn is_first_character(character: char) -> bool {
    character.is_ascii_lowercase() || character.is_ascii_digit()
}

fn is_later_character(character: char) -> bool {
    is_first_character(character) || matches!(character, '.' | '_' | '-')
}

/// The part of a call an attempt belongs to. Its text form is `""` for a unicast call and the group name for a
/// broadcast branch.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Branch {
    Unicast,
    Group(GroupName),
}

impl FromStr for Branch {
    type Err = GroupNameError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() {
            Ok(Self::Unicast)
        } else {
            text.parse().map(Self::Group)
        }
    }
}

impl fmt::Display for Branch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unicast => Ok(()),
            Self::Group(group) => group.fmt(f),
        }
    }
}

#[cfg(test)]
#[path = "group_test.rs"]
mod group_test;
