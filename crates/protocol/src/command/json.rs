//! Decode JSON before tagged dispatch. Ordinary Value decoding silently keeps
//! the last duplicate, including duplicates inside dynamic override values.

use super::MAX_SAFE_INTEGER;
use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::fmt;

pub(super) struct Checked(pub Value);

impl<'de> Deserialize<'de> for Checked {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Json).map(Self)
    }
}

struct Json;

impl<'de> Visitor<'de> for Json {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("command JSON with distinct keys and safe numbers")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Value, M::Error> {
        let mut fields = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if fields.contains_key(&key) {
                return Err(M::Error::custom("duplicate key"));
            }
            fields.insert(key, map.next_value::<Checked>()?.0);
        }
        Ok(Value::Object(fields))
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Value, S::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element::<Checked>()? {
            items.push(item.0);
        }
        Ok(Value::Array(items))
    }

    fn visit_unit<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E: Error>(self, b: bool) -> Result<Value, E> {
        Ok(b.into())
    }

    fn visit_str<E: Error>(self, s: &str) -> Result<Value, E> {
        Ok(s.into())
    }

    fn visit_u64<E: Error>(self, n: u64) -> Result<Value, E> {
        if n > MAX_SAFE_INTEGER {
            return Err(E::custom("unsafe integer"));
        }
        Ok(n.into())
    }

    fn visit_i64<E: Error>(self, n: i64) -> Result<Value, E> {
        if n.unsigned_abs() > MAX_SAFE_INTEGER {
            return Err(E::custom("unsafe integer"));
        }
        Ok(n.into())
    }

    fn visit_f64<E: Error>(self, n: f64) -> Result<Value, E> {
        if !n.is_finite() || n.abs() > MAX_SAFE_INTEGER as f64 {
            return Err(E::custom("unsafe number"));
        }
        // Normalize equivalent override values such as 1, 1.0 and 1e0.
        if n.fract() == 0.0 {
            return Ok((n as i64).into());
        }
        Ok(n.into())
    }
}
