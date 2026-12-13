use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

pub struct Host {
    out: Mutex<io::Stdout>,
    pending: Mutex<HashMap<String, Sender<Value>>>,
    seq: AtomicU64,
}

pub struct RunOut {
    pub code: i64,
    pub stderr: String,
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

    pub fn run(&self, cmd: &str, args: &[String], timeout_ms: u64) -> Result<RunOut, String> {
        let params = json!({ "cmd": cmd, "args": args, "timeout_ms": timeout_ms });
        let r = self.ask(
            "host.run",
            params,
            Duration::from_millis(timeout_ms + 15_000),
        )?;
        Ok(RunOut {
            code: r["code"].as_i64().unwrap_or(-1),
            stderr: r["stderr"].as_str().unwrap_or_default().to_string(),
        })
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
