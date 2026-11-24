//! Preference values: the property-list types CFPreferences stores.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Array(Vec<Value>),
    Dict(BTreeMap<String, Value>),
    Data(Vec<u8>),
    /// Seconds since 2001-01-01 (CFAbsoluteTime).
    Date(f64),
}

impl Value {
    /// Equality as the user means it: numbers compare by value (`1 == 1.0`), and booleans equal `0`/`1`, because
    /// apps and `defaults write` are inconsistent about which they store.
    pub fn matches(&self, other: &Value) -> bool {
        use Value::*;
        match (self, other) {
            (Array(a), Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.matches(y)),
            (Dict(a), Dict(b)) => a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| v.matches(w))),
            _ => match (self.as_number(), other.as_number()) {
                (Some(x), Some(y)) => x == y,
                _ => self == other,
            },
        }
    }

    fn as_number(&self) -> Option<f64> {
        match *self {
            Value::Bool(b) => Some(if b { 1.0 } else { 0.0 }),
            Value::Int(i) => Some(i as f64),
            Value::Float(f) => Some(f),
            _ => None,
        }
    }

    /// JSON form. Data and dates, which JSON lacks, become `{"$data": "<hex>"}` and `{"$date": <seconds>}`.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as J;
        match self {
            Value::Bool(b) => J::Bool(*b),
            Value::Int(i) => J::from(*i),
            Value::Float(f) => serde_json::Number::from_f64(*f).map(J::Number).unwrap_or(J::Null),
            Value::String(s) => J::String(s.clone()),
            Value::Array(a) => J::Array(a.iter().map(Value::to_json).collect()),
            Value::Dict(d) => J::Object(d.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
            Value::Data(bytes) => serde_json::json!({ "$data": bytes.iter().map(|b| format!("{b:02x}")).collect::<String>() }),
            Value::Date(t) => serde_json::json!({ "$date": t }),
        }
    }

    pub fn from_json(j: &serde_json::Value) -> Result<Value, String> {
        use serde_json::Value as J;
        Ok(match j {
            J::Null => return Err("null is not a preference value".into()),
            J::Bool(b) => Value::Bool(*b),
            J::Number(n) => match n.as_i64() {
                Some(i) if !n.is_f64() => Value::Int(i),
                _ => Value::Float(n.as_f64().ok_or("number out of range")?),
            },
            J::String(s) => Value::String(s.clone()),
            J::Array(a) => Value::Array(a.iter().map(Value::from_json).collect::<Result<_, _>>()?),
            J::Object(o) => {
                if o.len() == 1 {
                    if let Some(J::String(hex)) = o.get("$data") {
                        return parse_hex(hex).map(Value::Data);
                    }
                    if let Some(t) = o.get("$date").and_then(J::as_f64) {
                        return Ok(Value::Date(t));
                    }
                }
                Value::Dict(o.iter().map(|(k, v)| Ok((k.clone(), Value::from_json(v)?))).collect::<Result<_, String>>()?)
            }
        })
    }
}

fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err("odd-length hex in $data".into());
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| format!("bad hex in $data: {e}"))).collect()
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Float(x) if x.fract() == 0.0 && x.abs() < 1e15 => write!(f, "{x:.1}"),
            Value::Data(b) => write!(f, "<{} bytes>", b.len()),
            _ => write!(f, "{}", self.to_json()),
        }
    }
}

/// serde adapter so IR and ledger fields can hold a `Value`.
pub(crate) mod json {
    use super::Value;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Value, s: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&v.to_json(), s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
        Value::from_json(&serde_json::Value::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

impl serde::Serialize for Value {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        json::serialize(self, s)
    }
}

impl<'de> serde::Deserialize<'de> for Value {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
        json::deserialize(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenient_matching() {
        assert!(Value::Int(1).matches(&Value::Float(1.0)));
        assert!(Value::Bool(true).matches(&Value::Int(1)));
        assert!(!Value::Bool(true).matches(&Value::Int(2)));
        assert!(!Value::String("1".into()).matches(&Value::Int(1)));
        let a = Value::Array(vec![Value::Int(0), Value::Bool(true)]);
        let b = Value::Array(vec![Value::Bool(false), Value::Int(1)]);
        assert!(a.matches(&b));
    }

    #[test]
    fn json_round_trip() {
        let v = Value::Dict(BTreeMap::from([
            ("f".into(), Value::Float(1.0)),
            ("i".into(), Value::Int(3)),
            ("d".into(), Value::Data(vec![0, 255, 16])),
            ("t".into(), Value::Date(12.5)),
            ("a".into(), Value::Array(vec![Value::String("x".into())])),
        ]));
        let text = serde_json::to_string(&v).unwrap();
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v, back);
        assert!(back.to_string().contains("1.0"));
        // Exact float round trip (serde_json needs float_roundtrip for this).
        let f = Value::Float(1.004032258064516);
        assert_eq!(serde_json::from_str::<Value>(&serde_json::to_string(&f).unwrap()).unwrap(), f);
    }
}
