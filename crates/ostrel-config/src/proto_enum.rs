//! The Op Policy enums of `ostrel/options.proto`, read from config by their protobuf value names
//! (`AT_LEAST_ONCE`). Their zero value, `*_UNSPECIFIED`, means "unset" in protobuf; config leaves a field
//! unset by omitting it, so the zero value's name is rejected like any unknown name.

use std::fmt;

use ostrel_gateway_proto::ostrel::{self as proto, collect, group_selection};
use serde::de::{self, Deserialize, Deserializer, Visitor};

use crate::parsed::Parsed;

/// How to read one protobuf enum by name.
struct ProtoNames<T> {
    from_str_name: fn(&str) -> Option<T>,
    as_str_name: fn(&T) -> &'static str,
}

impl<T: Copy + Default + PartialEq + TryFrom<i32>> ProtoNames<T> {
    fn read<'de, D: Deserializer<'de>>(self, deserializer: D) -> Result<T, D::Error> {
        deserializer.deserialize_str(self)
    }

    /// The values after the zero value, in protobuf number order. Every enum read here numbers its values
    /// without gaps.
    fn specified_values() -> impl Iterator<Item = T> {
        (1..).map_while(|number| T::try_from(number).ok())
    }
}

impl<T: Copy + Default + PartialEq + TryFrom<i32>> Visitor<'_> for ProtoNames<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("one of ")?;
        for (index, value) in Self::specified_values().enumerate() {
            if index > 0 {
                formatter.write_str(", ")?;
            }
            write!(formatter, "`{}`", (self.as_str_name)(&value))?;
        }
        Ok(())
    }

    fn visit_str<E: de::Error>(self, name: &str) -> Result<T, E> {
        (self.from_str_name)(name)
            .filter(|value| *value != T::default())
            .ok_or_else(|| E::invalid_value(de::Unexpected::Str(name), &self))
    }
}

macro_rules! read_by_proto_name {
    ($($enumeration:ty),+ $(,)?) => {
        $(
            impl crate::parsed::ConfigName for $enumeration {
                fn config_name(&self) -> &str {
                    self.as_str_name()
                }
            }

            impl<'de> Deserialize<'de> for Parsed<$enumeration> {
                fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                    ProtoNames {
                        from_str_name: <$enumeration>::from_str_name,
                        as_str_name: <$enumeration>::as_str_name,
                    }
                    .read(deserializer)
                    .map(Parsed)
                }
            }
        )+
    };
}

read_by_proto_name!(
    proto::Dispatch,
    proto::Delivery,
    proto::Jitter,
    proto::RetryOn,
    proto::JsonUnknownFields,
    group_selection::Mode,
    collect::Policy,
);

#[cfg(test)]
#[path = "proto_enum_test.rs"]
mod proto_enum_test;
