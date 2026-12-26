//! What every section's `call` returns and how it reads arguments.
use crate::net::Fail;
use serde_json::Value;
use std::sync::{Mutex, MutexGuard};

/// A message meant for people: a locale key, with the other service's words after `|` when there are any.
pub const USER_ERROR: i64 = -32000;
pub const NOT_FOUND: i64 = -32601;

#[derive(Debug, Clone, PartialEq)]
pub struct Fault(pub i64, pub String);

pub type Out<T> = Result<T, Fault>;
pub type Rpc = Out<Value>;

pub fn user(key: impl Into<String>) -> Fault {
    Fault(USER_ERROR, key.into())
}

impl From<rusqlite::Error> for Fault {
    fn from(e: rusqlite::Error) -> Self {
        eprintln!("storage: {e}");
        user("error.storage")
    }
}

impl From<std::io::Error> for Fault {
    fn from(e: std::io::Error) -> Self {
        eprintln!("file: {e}");
        user("error.file")
    }
}

impl From<Fail> for Fault {
    fn from(f: Fail) -> Self {
        user(said(f.key(), &f.detail()))
    }
}

pub fn said(key: &str, detail: &str) -> String {
    if key == "error.said" && matches!(detail, "captcha" | "login" | "domain" | "address" | "server" | "tls" | "name") {
        format!("error.{detail}")
    } else if detail.is_empty() {
        key.to_string()
    } else {
        format!("{key}|{detail}")
    }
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

pub fn must(args: &Value, k: &str) -> Out<String> {
    opt(args, k).ok_or_else(|| user(format!("error.need_{k}")))
}

pub fn num(args: &Value, k: &str) -> f64 {
    args[k].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0)
}

pub fn int(args: &Value, k: &str) -> i64 {
    num(args, k).round() as i64
}

pub fn yes(args: &Value, k: &str) -> bool {
    args[k].as_bool().unwrap_or(false)
}

pub fn ids(args: &Value) -> Vec<String> {
    list(args, "ids")
}

pub fn list(args: &Value, k: &str) -> Vec<String> {
    args[k]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}
