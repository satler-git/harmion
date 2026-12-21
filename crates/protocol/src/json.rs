//! Preserve JSON objects even when their keys coincide with serde_json's private
//! arbitrary-precision number marker. Inspect raw token kinds before conversion.
use crate::{CodecError, MAX_APP_RESPONSE_BYTES};
use serde_json::{Value, value::RawValue};

pub fn decode_app_json(bytes: &[u8]) -> Result<Value, CodecError> {
    if bytes.len() > MAX_APP_RESPONSE_BYTES {
        return Err(CodecError::TooLarge);
    }
    let raw: &RawValue = serde_json::from_slice(bytes).map_err(|_| CodecError::InvalidJson)?;
    convert(raw, 0)
}

/// Decode JSON that will be handed to `serde_json::from_value`.
///
/// `Value`'s own deserializer treats an object whose first key is one of
/// serde_json's private marker names as a number or raw value, so `from_value`
/// would silently change the wire data after `decode_app_json` preserved it.
/// Typed decoders that must not diverge from the validated bytes reject the
/// reserved markers instead.
pub fn decode_app_json_strict(bytes: &[u8]) -> Result<Value, CodecError> {
    let value = decode_app_json(bytes)?;
    reject_reserved_markers(&value)?;
    Ok(value)
}

const RESERVED_NUMBER: &str = "$serde_json::private::Number";
const RESERVED_RAW_VALUE: &str = "$serde_json::private::RawValue";

fn reject_reserved_markers(value: &Value) -> Result<(), CodecError> {
    match value {
        Value::Object(fields) => {
            if fields.contains_key(RESERVED_NUMBER) || fields.contains_key(RESERVED_RAW_VALUE) {
                return Err(CodecError::InvalidJson);
            }
            for value in fields.values() {
                reject_reserved_markers(value)?;
            }
        }
        Value::Array(values) => {
            for value in values {
                reject_reserved_markers(value)?;
            }
        }
        _ => {}
    }
    Ok(())
}
/// Object entries with duplicate keys rejected. `BTreeMap` would silently keep
/// the last value, which is not the canonical reading every other parser agrees
/// on (PD-4).
struct Fields<'de>(Vec<(String, &'de RawValue)>);

impl<'de> serde::de::Deserialize<'de> for Fields<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FieldsVisitor;
        impl<'de> serde::de::Visitor<'de> for FieldsVisitor {
            type Value = Fields<'de>;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut fields: Vec<(String, &'de RawValue)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, &'de RawValue>()? {
                    if fields.iter().any(|(existing, _)| *existing == key) {
                        return Err(serde::de::Error::custom("duplicate object key"));
                    }
                    fields.push((key, value));
                }
                Ok(Fields(fields))
            }
        }
        deserializer.deserialize_map(FieldsVisitor)
    }
}

fn convert(raw: &RawValue, depth: usize) -> Result<Value, CodecError> {
    if depth > 128 {
        return Err(CodecError::TooDeep);
    }
    let text = raw.get();
    Ok(match text.as_bytes().first() {
        Some(b'{') => {
            let fields: Fields = serde_json::from_str(text).map_err(|_| CodecError::InvalidJson)?;
            Value::Object(
                fields
                    .0
                    .into_iter()
                    .map(|(k, v)| Ok((k, convert(v, depth + 1)?)))
                    .collect::<Result<_, CodecError>>()?,
            )
        }
        Some(b'[') => {
            let values: Vec<&RawValue> =
                serde_json::from_str(text).map_err(|_| CodecError::InvalidJson)?;
            Value::Array(
                values
                    .into_iter()
                    .map(|v| convert(v, depth + 1))
                    .collect::<Result<_, _>>()?,
            )
        }
        _ => serde_json::from_str(text).map_err(|_| CodecError::InvalidJson)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_object_keys_are_rejected() {
        // A `BTreeMap` would keep the last value and silently change the body.
        assert_eq!(
            decode_app_json(br#"{"a":1,"a":2}"#),
            Err(CodecError::InvalidJson)
        );
        assert_eq!(
            decode_app_json(br#"{"a":1,"b":{"c":1,"c":2}}"#),
            Err(CodecError::InvalidJson)
        );
        assert!(decode_app_json(br#"{"a":1,"b":2}"#).is_ok());
    }
}
