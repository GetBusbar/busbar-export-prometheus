// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Busbar integer-token JSON Schema profile and `jsonschema` bridge backed by `sonic-rs`.
//! Validate via [`instance`] so numbers follow `sonic-rs`'s typed reader semantics.

use jsonschema::{Keyword, ValidationError, Validator};

/// Owned `jsonschema` value type, named via its trait to avoid importing `serde_json`.
pub type Value = <jsonschema::json::SerdeJson as jsonschema::json::Json>::StringBuffer;

/// Parses JSON via `sonic-rs` and converts node-by-node into [`Value`].
/// Direct deserialization into a third-party type fails under `arbitrary_precision` because
/// numbers arrive as exact-number token maps rather than numeric primitives.
#[must_use]
pub fn json(text: &[u8]) -> Value {
    let document: sonic_rs::Value = sonic_rs::from_slice(text).expect("a test states JSON");
    foreign(&document)
}

fn foreign(node: &sonic_rs::Value) -> Value {
    use sonic_rs::{JsonContainerTrait, JsonType, JsonValueTrait};
    match node.get_type() {
        JsonType::Null => Value::Null,
        JsonType::Boolean => Value::Bool(node.as_bool() == Some(true)),
        JsonType::Number => match (node.as_u64(), node.as_i64()) {
            (Some(unsigned), _) => Value::from(unsigned),
            (None, Some(signed)) => Value::from(signed),
            (None, None) => Value::from(node.as_f64().expect("a JSON number")),
        },
        JsonType::String => Value::String(node.as_str().unwrap_or_default().to_owned()),
        JsonType::Array => Value::Array(
            node.as_array()
                .map(|items| items.iter().map(foreign).collect())
                .unwrap_or_default(),
        ),
        JsonType::Object => Value::Object(
            node.as_object()
                .map(|members| {
                    members
                        .iter()
                        .map(|(key, value)| (key.to_owned(), foreign(value)))
                        .collect()
                })
                .unwrap_or_default(),
        ),
    }
}

/// Compiles a standard JSON Schema 2020-12 validator without the Busbar profile.
pub fn standard(schema: &Value) -> Result<Validator, ValidationError<'static>> {
    jsonschema::validator_for(schema)
}

/// Parses settings JSON using `sonic-rs` typed-reader semantics (`u64`, then `i64`, then `f64`)
/// so integer-token validation matches the native settings parser.
pub fn instance(settings: &[u8]) -> sonic_rs::Result<Value> {
    // Pre-validate full JSON grammar and depth limits before walking tokens.
    sonic_rs::from_slice::<sonic_rs::Value>(settings)?;
    Tokens {
        text: settings,
        at: 0,
    }
    .value()
}

struct Tokens<'t> {
    text: &'t [u8],
    at: usize,
}

impl Tokens<'_> {
    fn peek(&mut self) -> u8 {
        while matches!(self.text[self.at], b' ' | b'\t' | b'\n' | b'\r') {
            self.at += 1;
        }
        self.text[self.at]
    }

    fn value(&mut self) -> sonic_rs::Result<Value> {
        Ok(match self.peek() {
            b'{' => {
                self.at += 1;
                let mut members = Vec::new();
                let mut seen = std::collections::BTreeSet::new();
                while self.peek() != b'}' {
                    let key = self.string()?;
                    if !seen.insert(key.clone()) {
                        return Err(sonic_rs::from_slice::<u8>(b"").unwrap_err());
                    }
                    self.peek();
                    self.at += 1;
                    let value = self.value()?;
                    members.push((key, value));
                    if self.peek() == b',' {
                        self.at += 1;
                    }
                }
                self.at += 1;
                Value::Object(members.into_iter().collect())
            }
            b'[' => {
                self.at += 1;
                let mut array = Vec::new();
                while self.peek() != b']' {
                    array.push(self.value()?);
                    if self.peek() == b',' {
                        self.at += 1;
                    }
                }
                self.at += 1;
                Value::Array(array)
            }
            b'"' => Value::String(self.string()?),
            b't' => self.literal(Value::Bool(true), 4),
            b'f' => self.literal(Value::Bool(false), 5),
            b'n' => self.literal(Value::Null, 4),
            _ => self.number()?,
        })
    }

    fn literal(&mut self, value: Value, len: usize) -> Value {
        self.at += len;
        value
    }

    fn string(&mut self) -> sonic_rs::Result<String> {
        let start = self.at;
        self.at += 1;
        while self.text[self.at] != b'"' {
            self.at += if self.text[self.at] == b'\\' { 2 } else { 1 };
        }
        self.at += 1;
        sonic_rs::from_slice(&self.text[start..self.at])
    }

    fn number(&mut self) -> sonic_rs::Result<Value> {
        let start = self.at;
        while self
            .text
            .get(self.at)
            .is_some_and(|&b| matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'))
        {
            self.at += 1;
        }
        let token = &self.text[start..self.at];
        if let Ok(unsigned) = sonic_rs::from_slice::<u64>(token) {
            return Ok(Value::from(unsigned));
        }
        if let Ok(signed) = sonic_rs::from_slice::<i64>(token) {
            return Ok(Value::from(signed));
        }
        sonic_rs::from_slice::<f64>(token).map(Value::from)
    }
}

struct IntegerToken {
    signed: bool,
    nullable: bool,
}

impl<'i> Keyword<'i> for IntegerToken {
    fn validate(&self, instance: &'i Value) -> Result<(), ValidationError<'i>> {
        if self.is_valid(instance) {
            Ok(())
        } else {
            Err(ValidationError::custom("expected a Busbar integer token"))
        }
    }

    fn is_valid(&self, instance: &'i Value) -> bool {
        if instance.is_null() && self.nullable {
            return true;
        }
        if self.signed {
            instance.as_i64().is_some()
        } else {
            instance.as_u64().is_some()
        }
    }
}

/// Compiles a JSON Schema validator with Busbar's `integer-token-v1` profile when declared.
pub fn validator(schema: &Value) -> Result<Validator, ValidationError<'_>> {
    let profile = match schema.get("x-busbar-settings-profile") {
        None => false,
        Some(value) if value.as_str() == Some("integer-token-v1") => true,
        Some(_) => return Err(ValidationError::schema("unknown Busbar settings profile")),
    };
    jsonschema::options()
        .with_keyword("x-busbar-integer-token", move |parent, value, _| {
            if !profile {
                return Err(ValidationError::schema(
                    "x-busbar-integer-token requires integer-token-v1 settings profile",
                ));
            }
            let nullable = match parent.get("type") {
                Some(Value::String(kind)) if kind == "integer" => false,
                Some(Value::Array(kinds))
                    if kinds.iter().any(|kind| kind.as_str() == Some("integer"))
                        && kinds
                            .iter()
                            .all(|kind| matches!(kind.as_str(), Some("integer" | "null"))) =>
                {
                    kinds.iter().any(|kind| kind.as_str() == Some("null"))
                }
                _ => {
                    return Err(ValidationError::schema(
                        "x-busbar-integer-token requires integer or integer/null type",
                    ))
                }
            };
            let signed = match value.as_str() {
                Some("signed") => true,
                Some("unsigned") => false,
                _ => {
                    return Err(ValidationError::schema(
                        "x-busbar-integer-token must be signed or unsigned",
                    ));
                }
            };
            Ok(Box::new(IntegerToken { signed, nullable }))
        })
        .build(schema)
}

#[cfg(test)]
#[path = "integer_token_tests.rs"]
mod tests;
