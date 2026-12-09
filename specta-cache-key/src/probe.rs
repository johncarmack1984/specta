//! Asks serde which keys a type reads, without any input.
//!
//! serde_derive passes a struct's full key list, aliases included, to
//! `Deserializer::deserialize_struct`, and calls `deserialize_map` instead
//! when the struct flattens a field. A deserializer that records the call and
//! stops gives serde's own answer, which the export checks against what the
//! type graph says. That catches a `#[specta(skip_attr = "serde")]`, a type
//! override or a hand-written `Deserialize` that the graph cannot see.

use std::fmt;

use serde::{
    Deserializer,
    de::{self, DeserializeOwned, Visitor},
};

/// What a type's `Deserialize` impl asked of the deserializer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Probed {
    /// `deserialize_struct`, with every key serde accepts.
    Struct(&'static [&'static str]),
    /// `deserialize_map`, which serde uses for a struct with a flattened
    /// field.
    Map,
    /// Anything else.
    Other,
}

/// Runs `T::deserialize` against a deserializer that records the first call.
pub(crate) fn probe<T: DeserializeOwned>() -> Probed {
    match T::deserialize(Recorder) {
        Ok(_) => Probed::Other,
        Err(Stop(probed)) => probed,
    }
}

#[derive(Debug)]
struct Stop(Probed);

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("specta-cache-key's key probe stopped the deserializer")
    }
}

impl std::error::Error for Stop {}

impl de::Error for Stop {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self(Probed::Other)
    }
}

struct Recorder;

impl<'de> Deserializer<'de> for Recorder {
    type Error = Stop;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Stop> {
        Err(Stop(Probed::Other))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Stop> {
        Err(Stop(Probed::Struct(fields)))
    }

    fn deserialize_map<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Stop> {
        Err(Stop(Probed::Map))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
        byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct enum
        identifier ignored_any
    }
}
