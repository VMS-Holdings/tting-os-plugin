use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

/// Requests from the plugin to the app (`host.*`) over the same stdio pipe. Replies are matched by id.
pub struct Host {
    out: Mutex<io::Stdout>,
    pending: Mutex<HashMap<String, Sender<Value>>>,
    seq: AtomicU64,
}

impl Host {
    pub fn new() -> Self {
        Host {
            out: Mutex::new(io::stdout()),
            pending: Mutex::new(HashMap::new()),
            seq: AtomicU64::new(0),
        }
    }

    pub fn send(&self, msg: &Value) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(out, "{msg}");
        let _ = out.flush();
    }

    fn next_id(&self) -> String {
        format!("p:{}", self.seq.fetch_add(1, Ordering::Relaxed) + 1)
    }

    pub fn ask(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id();
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), tx);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let reply = rx.recv_timeout(timeout);
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        let reply = reply.map_err(|_| format!("{method} timed out"))?;
        match reply.get("error") {
            Some(e) => Err(e["message"].as_str().unwrap_or("host error").to_string()),
            None => Ok(reply["result"].clone()),
        }
    }

    pub fn notify(&self, key: &str, vars: Value, level: &str) {
        let params = json!({ "key": key, "vars": vars, "level": level });
        self.send(&json!({ "jsonrpc": "2.0", "id": self.next_id(), "method": "host.notify", "params": params }));
    }

    /// A key this plugin keeps with the app, such as `inlet.<id>.access_key`.
    pub fn secret(&self, key: &str) -> Option<String> {
        let r = self
            .ask("host.secret", json!({ "key": key }), Duration::from_secs(15))
            .ok()?;
        r["value"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    }

    /// `None` removes it.
    pub fn set_secret(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        self.ask(
            "host.set_secret",
            json!({ "key": key, "value": value }),
            Duration::from_secs(15),
        )
        .map(|_| ())
    }

    /// The signed-in account's country, when there is one.
    pub fn country(&self) -> Option<String> {
        self.ask("host.account", json!({}), Duration::from_secs(20))
            .ok()?["country"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from)
    }

    /// `host.model_json` with the plugin's model setting: `auto` asks for the app's batch model.
    pub fn model_json(
        &self,
        model: &str,
        system: &str,
        input: &Value,
        schema: &Value,
        timeout_s: u64,
    ) -> Result<Value, String> {
        let mut params = json!({ "system": system, "input": input.to_string(), "schema": schema, "timeout_s": timeout_s });
        if model.is_empty() || model == "auto" {
            params["role"] = json!("batch");
        } else {
            params["model"] = json!(model);
        }
        let reply = self.ask(
            "host.model_json",
            params,
            Duration::from_secs(timeout_s + 30),
        )?;
        Ok(reply["value"].clone())
    }

    /// `host.call`: an app RPC inside the scopes in `permissions.app`. `memory:read` may wait on an approval window.
    pub fn app(&self, method: &str, args: Value) -> Result<Value, String> {
        self.ask(
            "host.call",
            json!({ "method": method, "args": args }),
            Duration::from_secs(150),
        )
    }

    pub fn deliver(&self, reply: Value) {
        let Some(id) = reply["id"].as_str() else {
            return;
        };
        if let Some(tx) = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
        {
            let _ = tx.send(reply);
        }
    }
}
