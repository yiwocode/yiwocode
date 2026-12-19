//! Validated JSON primitives. Never derive diagnostics for credential-bearing data.

use crate::DecodeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

pub(crate) const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Non-empty text with an optional schema length bound in Unicode characters.
/// Take particular care with encoded buffers and any copies made by the caller.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(try_from = "String")]
pub struct Text<const MAX: usize = { usize::MAX }>(Zeroizing<String>);

/// Opaque wire identifier of at most 128 Unicode characters. Validate its origin separately.
pub type Id = Text<128>;

impl<const MAX: usize> TryFrom<String> for Text<MAX> {
    type Error = DecodeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let text = Zeroizing::new(value);
        if text.is_empty() || (text.len() > MAX && text.chars().count() > MAX) {
            return Err(DecodeError::InvalidPayload);
        }
        Ok(Self(text))
    }
}

impl<const MAX: usize> Text<MAX> {
    /// Borrow the plaintext for its intended use. Never include credentials in diagnostics.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Transfer the zeroizing buffer. The caller must also protect any copies.
    pub fn into_inner(self) -> Zeroizing<String> {
        self.0
    }
}

impl<const MAX: usize> Serialize for Text<MAX> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// An RFC 3339 date-time, preserving the original fractional precision and offset.
#[derive(Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct Timestamp(String);

impl TryFrom<String> for Timestamp {
    type Error = DecodeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        // The time parser accepts arbitrary date/time separators. The JSON
        // date-time format requires the RFC 3339 letter.
        if !matches!(value.as_bytes().get(10), Some(b'T' | b't')) {
            return Err(DecodeError::InvalidPayload);
        }
        OffsetDateTime::parse(&value, &Rfc3339).map_err(|_| DecodeError::InvalidPayload)?;
        Ok(Self(value))
    }
}

impl Timestamp {
    /// Borrow the original validated date-time. Check expiry against a trusted clock separately.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

// A missing optional property is distinct from an explicit JSON null.
pub(crate) fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

// JSON unit enums can also deserialize from an externally tagged object.
// Only allow the documented scalar spelling in a protocol field.
pub(crate) fn string_enum<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    use serde::de::IntoDeserializer;
    T::deserialize(String::deserialize(d)?.into_deserializer())
}
