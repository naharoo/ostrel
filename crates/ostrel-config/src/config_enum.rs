//! Closed sets of config values spelled by name, such as `backend.kind: redis`. Each name is written
//! once, in the [`config_enum!`] declaration, and serves both reading and display.

use std::fmt;

use serde::Deserializer;
use serde::de::{self, Visitor};

/// Declares a config enum whose variants are each followed by their config name:
/// `Memory = "memory",`. Adds `ALL`, `name()`, `Display` and `Deserialize`; derives `Debug`, `Clone`,
/// `Copy`, `PartialEq`, `Eq` and `Hash`.
macro_rules! config_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $enumeration:ident {
            $( $(#[$variant_meta:meta])* $variant:ident = $name:literal, )+
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        $vis enum $enumeration {
            $( $(#[$variant_meta])* $variant, )+
        }

        impl $enumeration {
            /// Every value, in declaration order.
            $vis const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The name config spells this value with.
            $vis const fn name(self) -> &'static str {
                match self {
                    $( Self::$variant => $name, )+
                }
            }
        }

        impl ::std::fmt::Display for $enumeration {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl ::serde::Serialize for $enumeration {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.name())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $enumeration {
            fn deserialize<D: ::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                $crate::config_enum::read(deserializer, Self::ALL, Self::name)
            }
        }
    };
}

/// Reads the value of `all` whose `name` is the string; any other string is an invalid value whose
/// message lists the accepted names.
pub(crate) fn read<'de, D: Deserializer<'de>, T: Copy>(
    deserializer: D,
    all: &'static [T],
    name: fn(T) -> &'static str,
) -> Result<T, D::Error> {
    deserializer.deserialize_str(Names { all, name })
}

struct Names<T: 'static> {
    all: &'static [T],
    name: fn(T) -> &'static str,
}

impl<T: Copy> Visitor<'_> for Names<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("one of ")?;
        for (index, value) in self.all.iter().enumerate() {
            if index > 0 {
                formatter.write_str(", ")?;
            }
            write!(formatter, "`{}`", (self.name)(*value))?;
        }
        Ok(())
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<T, E> {
        self.all
            .iter()
            .copied()
            .find(|value| (self.name)(*value) == text)
            .ok_or_else(|| E::invalid_value(de::Unexpected::Str(text), &self))
    }
}

#[cfg(test)]
#[path = "config_enum_test.rs"]
mod config_enum_test;
