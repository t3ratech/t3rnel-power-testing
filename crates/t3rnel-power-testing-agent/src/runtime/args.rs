//! Reading and scrubbing the arguments of a tool call.

use serde_json::{json, Value};

pub(crate) fn req_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(String::from)
        .ok_or_else(|| format!("{key} required"))
}

pub(crate) fn opt_any_str(args: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| args.get(*k).and_then(|v| v.as_str()))
        .map(String::from)
}

pub(crate) fn req_ref(args: &Value) -> Result<String, String> {
    opt_any_str(args, &["ref", "reference"]).ok_or_else(|| "ref required".to_string())
}

pub(crate) fn opt_ref(args: &Value) -> Option<String> {
    opt_any_str(args, &["ref", "reference"])
}

pub(crate) fn scrub_arg_fields(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, val) in map {
                let kl = k.to_ascii_lowercase();
                if matches!(
                    kl.as_str(),
                    "password" | "token" | "secret" | "api_key" | "authorization" | "cookie"
                ) {
                    out.insert(k.clone(), json!("[REDACTED]"));
                } else {
                    out.insert(k.clone(), scrub_arg_fields(val));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(scrub_arg_fields).collect()),
        other => other.clone(),
    }
}

/// The URL a tool call names, if any. A vault `entry` is a secret name, not a
/// place: `vault_login` acts on the surface's own origin.
pub(crate) fn explicit_target(args: &Value) -> Option<String> {
    args.get("url")
        .and_then(|v| v.as_str())
        .or_else(|| args.get("target").and_then(|v| v.as_str()))
        .map(String::from)
}
