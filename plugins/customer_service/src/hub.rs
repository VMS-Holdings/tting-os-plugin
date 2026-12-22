//! Host JSON-RPC: one process for the six sections. `data.query` is `query` of the data section.
use crate::host::Host;
use crate::link::Link;
use crate::rpc::{NOT_FOUND, Rpc, USER_ERROR, scoped};
use crate::{alert, assist, board, cx, data, docs};
use serde_json::{Value, json};
use std::io::{self, BufRead};
use std::sync::Arc;
use std::thread;

pub struct Hub {
    host: Arc<Host>,
    data: Arc<data::app::App>,
    board: Arc<board::app::App>,
    alert: Arc<alert::app::App>,
    assist: Arc<assist::app::App>,
    docs: Arc<docs::app::App>,
    cx: Arc<cx::app::App>,
}

impl Hub {
    pub fn new() -> Arc<Self> {
        Arc::new_cyclic(|hub| {
            let host = Arc::new(Host::new());
            let link = |section| Link::new(section, host.clone(), hub.clone());
            Hub {
                data: Arc::new(data::app::App::new(link("data"))),
                board: Arc::new(board::app::App::new(link("board"))),
                alert: Arc::new(alert::app::App::new(link("alert"))),
                assist: Arc::new(assist::app::App::new(link("assist"))),
                docs: Arc::new(docs::app::App::new(link("docs"))),
                cx: Arc::new(cx::app::App::new(link("cx"))),
                host,
            }
        })
    }

    pub fn call(&self, section: &str, method: &str, args: &Value) -> Rpc {
        match section {
            "data" => self.data.call(method, args),
            "board" => self.board.call(method, args),
            "alert" => self.alert.call(method, args),
            "assist" => self.assist.call(method, args),
            "docs" => self.docs.call(method, args),
            "cx" => self.cx.call(method, args),
            _ => Err((NOT_FOUND, format!("method not found: {section}.{method}"))),
        }
    }

    /// The same lifecycle message for every section, data first: the others read it.
    /// One failing section does not keep the message from the rest.
    fn all(&self, method: &str, p: &Value) -> Rpc {
        let sent = [
            self.data.handle(method, p),
            self.board.handle(method, p),
            self.alert.handle(method, p),
            self.assist.handle(method, p),
            self.docs.handle(method, p),
            self.cx.handle(method, p),
        ];
        sent.into_iter()
            .collect::<Result<Vec<_>, _>>()
            .map(|_| Value::Null)
    }

    fn methods() -> Vec<String> {
        let of = |section: &str, list: &[&str]| {
            list.iter()
                .map(|m| format!("{section}.{m}"))
                .collect::<Vec<_>>()
        };
        [
            of("data", &data::app::METHODS),
            of("board", &board::app::METHODS),
            of("alert", &alert::app::METHODS),
            of("assist", &assist::app::METHODS),
            of("docs", &docs::app::METHODS),
            of("cx", &cx::app::METHODS),
        ]
        .concat()
    }

    pub fn handle(&self, method: &str, p: &Value) -> Rpc {
        match method {
            "activate" => {
                self.all(method, p)?;
                Ok(
                    json!({ "methods": Self::methods(), "tick": true, "page": false, "events": false }),
                )
            }
            "tick" | "config_changed" | "lang_changed" => self.all(method, p),
            "call" => {
                let name = p["method"].as_str().unwrap_or_default();
                let (section, m) = name
                    .split_once('.')
                    .ok_or((NOT_FOUND, format!("method not found: {name}")))?;
                self.call(section, m, &p["args"]).map_err(|(code, m)| {
                    (
                        code,
                        if code == USER_ERROR {
                            scoped(section, m)
                        } else {
                            m
                        },
                    )
                })
            }
            "page" => Ok(Value::Null),
            _ => Err((NOT_FOUND, format!("method not found: {method}"))),
        }
    }
}

fn response(id: Value, result: Rpc) -> Value {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    }
}

pub fn serve() {
    let hub = Hub::new();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(method) = msg["method"].as_str().map(str::to_string) else {
            hub.host.deliver(msg);
            continue;
        };
        if method == "dispose" {
            if let Some(id) = msg.get("id") {
                hub.host.send(&response(id.clone(), Ok(Value::Null)));
            }
            break;
        }
        let hub = hub.clone();
        thread::spawn(move || {
            let result = hub.handle(&method, &msg["params"]);
            if let Some(id) = msg.get("id") {
                hub.host.send(&response(id.clone(), result));
            }
        });
    }
}
