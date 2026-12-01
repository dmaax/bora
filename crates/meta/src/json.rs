//! Helpers mirroring Prism's `Json::require*` (strict) and `QJsonValue::to*` (lenient).

use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct JsonError(pub String);

pub type Obj = Map<String, Value>;

pub fn require_string(v: Option<&Value>, what: &str) -> Result<String, JsonError> {
    match v {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err(JsonError(format!("{what} is not a string"))),
    }
}

/// `optionalString`: absent → empty, present but not a string → error.
pub fn optional_string(o: &Obj, key: &str) -> Result<String, JsonError> {
    match o.get(key) {
        None => Ok(String::new()),
        v => require_string(v, key),
    }
}

pub fn require_object<'a>(v: Option<&'a Value>, what: &str) -> Result<&'a Obj, JsonError> {
    v.and_then(Value::as_object).ok_or_else(|| JsonError(format!("{what} is not an object")))
}

pub fn require_array<'a>(v: Option<&'a Value>, what: &str) -> Result<&'a Vec<Value>, JsonError> {
    v.and_then(Value::as_array).ok_or_else(|| JsonError(format!("{what} is not an array")))
}

/// `Json::requireInteger`: a JSON number with an integral value.
pub fn require_integer(v: Option<&Value>, what: &str) -> Result<i64, JsonError> {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
            .ok_or_else(|| JsonError(format!("{what} is not an integer"))),
        _ => Err(JsonError(format!("{what} is not an integer"))),
    }
}

pub fn require_bool(v: Option<&Value>, what: &str) -> Result<bool, JsonError> {
    v.and_then(Value::as_bool).ok_or_else(|| JsonError(format!("{what} is not a boolean")))
}

/// `QJsonValue::toString()`
pub fn to_qstring(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or_default().to_owned()
}
