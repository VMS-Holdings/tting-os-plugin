//! What every section's `call` returns and how it reads arguments.
use serde_json::Value;
use std::sync::{Mutex, MutexGuard};

/// A message meant for people: a locale key or `HTTP <code>`.
pub const USER_ERROR: i64 = -32000;
pub const NOT_FOUND: i64 = -32601;

pub type Rpc = Result<Value, (i64, String)>;

pub fn user(key: impl Into<String>) -> (i64, String) {
    (USER_ERROR, key.into())
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn s(args: &Value, k: &str) -> String {
    args[k].as_str().unwrap_or_default().trim().to_string()
}

pub fn opt(args: &Value, k: &str) -> Option<String> {
    Some(s(args, k)).filter(|v| !v.is_empty())
}

/// `error.no_metric` of the data section is `data.error.no_metric` everywhere else.
pub fn scoped(section: &str, message: String) -> String {
    if message.starts_with("error.") {
        format!("{section}.{message}")
    } else {
        message
    }
}
