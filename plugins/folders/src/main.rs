//! folders: the "Folders" view of the tting-os task screen. Line-delimited JSON-RPC with the host on stdin/stdout.
//! Folders live in the plugin's own SQLite file (`TTING_OS_PLUGIN_DB`); tasks are read and changed through `host.call`.
mod store;

use std::collections::VecDeque;
use std::env;
use std::io::{self, BufRead, Write};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{Value, json};
use store::{FolderPatch, UserError};

const METHOD_NOT_FOUND: i64 = -32601;
/// Shown to the person as it is (tting-os plugin protocol).
const USER_ERROR: i64 = -32000;
const TASKS_LIMIT: i64 = 2000;
const PRUNE_EVERY: Duration = Duration::from_secs(30);
const METHODS: [&str; 11] = [
    "tree",
    "folder_create",
    "folder_update",
    "folder_move",
    "folder_archive",
    "task_place",
    "task_restore",
    "task_unlink",
    "cell_set",
    "kind_create",
    "prune",
];

type RpcResult = Result<Value, (i64, String)>;

fn user(e: UserError) -> (i64, String) {
    (USER_ERROR, e.0)
}

fn send(out: &mut impl Write, msg: &Value) -> io::Result<()> {
    writeln!(out, "{msg}")?;
    out.flush()
}

/// Reads host messages and answers to our own `host.*` requests. Host requests that arrive while we wait are queued.
struct Host<I: Iterator<Item = io::Result<String>>> {
    lines: I,
    queue: VecDeque<Value>,
    seq: u64,
}

impl<I: Iterator<Item = io::Result<String>>> Host<I> {
    fn next(&mut self) -> Option<Value> {
        if let Some(m) = self.queue.pop_front() {
            return Some(m);
        }
        loop {
            let line = self.lines.next()?.ok()?;
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                return Some(v);
            }
        }
    }

    fn call(&mut self, out: &mut impl Write, method: &str, args: Value) -> RpcResult {
        self.seq += 1;
        let id = format!("p:{}", self.seq);
        let params = json!({ "method": method, "args": args });
        send(
            out,
            &json!({ "jsonrpc": "2.0", "id": id, "method": "host.call", "params": params }),
        )
        .map_err(|e| (-32603, e.to_string()))?;
        loop {
            let line = self
                .lines
                .next()
                .ok_or((-32603, "host closed".to_string()))?
                .map_err(|e| (-32603, e.to_string()))?;
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if v.get("method").is_some() {
                self.queue.push_back(v);
                continue;
            }
            if v["id"] != id.as_str() {
                continue;
            }
            return match v.get("error") {
                Some(e) if !e.is_null() => Err((
                    e["code"].as_i64().unwrap_or(-32603),
                    e["message"].as_str().unwrap_or("error").to_string(),
                )),
                _ => Ok(v["result"].clone()),
            };
        }
    }
}

struct Plugin {
    db: Option<Connection>,
    pruned_at: Option<Instant>,
}

impl Plugin {
    fn db(&mut self) -> Result<&mut Connection, (i64, String)> {
        if self.db.is_none() {
            let path = env::var("TTING_OS_PLUGIN_DB")
                .map_err(|_| (USER_ERROR, "no storage".to_string()))?;
            self.db = Some(store::open(&path).map_err(user)?);
        }
        Ok(self.db.as_mut().expect("db"))
    }

    fn call<I: Iterator<Item = io::Result<String>>>(
        &mut self,
        host: &mut Host<I>,
        out: &mut impl Write,
        method: &str,
        a: &Value,
    ) -> RpcResult {
        let s = |k: &str| a[k].as_str().filter(|x| !x.is_empty());
        let ws = s("workspace").unwrap_or("default").to_string();
        match method {
            "tree" => {
                let projects =
                    workspace_projects(&host.call(out, "projects.list", json!({}))?, &ws);
                let c = self.db()?;
                store::sync_projects(c, &ws, &projects).map_err(user)?;
                store::tree(c, &ws).map_err(user)
            }
            "folder_create" => {
                let kind = s("kind").unwrap_or(store::DEFAULT_KIND);
                let id = store::create_folder(
                    self.db()?,
                    &ws,
                    s("parent_id"),
                    kind,
                    s("name").unwrap_or(""),
                    s("emoji"),
                )
                .map_err(user)?;
                Ok(json!({ "id": id }))
            }
            "folder_update" => {
                let p = FolderPatch {
                    name: s("name"),
                    emoji: a.get("emoji").map(|e| e.as_str().filter(|x| !x.is_empty())),
                    kind: s("kind"),
                };
                store::update_folder(self.db()?, s("id").unwrap_or(""), &p).map_err(user)?;
                Ok(json!({ "ok": true }))
            }
            "folder_move" => {
                let moved = store::move_folder(self.db()?, s("id").unwrap_or(""), s("parent_id"))
                    .map_err(user)?;
                for t in &moved.tasks {
                    retag(host, out, t, moved.project.as_deref())?;
                }
                Ok(json!({ "ok": true, "retagged": moved.tasks.len() }))
            }
            "folder_archive" => {
                let on = a["archived"].as_bool().unwrap_or(true);
                store::set_archived(self.db()?, s("id").unwrap_or(""), on).map_err(user)?;
                Ok(json!({ "ok": true }))
            }
            "task_place" => {
                let task = s("task_id").unwrap_or("");
                let project = store::place_task(self.db()?, task, s("folder_id")).map_err(user)?;
                if project.as_deref() != s("project") {
                    retag(host, out, task, project.as_deref())?;
                }
                Ok(json!({ "ok": true, "project": project }))
            }
            "task_restore" => {
                store::restore_task(self.db()?, s("task_id").unwrap_or("")).map_err(user)?;
                Ok(json!({ "ok": true }))
            }
            "task_unlink" => {
                store::unlink(self.db()?, s("task_id").unwrap_or("")).map_err(user)?;
                Ok(json!({ "ok": true }))
            }
            "cell_set" => {
                let (x, y) = (a["x"].as_i64().unwrap_or(-1), a["y"].as_i64().unwrap_or(-1));
                store::set_cell(
                    self.db()?,
                    &ws,
                    s("container").unwrap_or(store::DESKTOP),
                    s("entry").unwrap_or(""),
                    x,
                    y,
                )
                .map_err(user)?;
                Ok(json!({ "ok": true }))
            }
            "kind_create" => {
                let id = store::create_kind(
                    self.db()?,
                    &ws,
                    s("name").unwrap_or(""),
                    s("emoji").unwrap_or(""),
                )
                .map_err(user)?;
                Ok(json!({ "id": id }))
            }
            "prune" => Ok(json!({ "removed": self.prune(host, out)? })),
            other => Err((METHOD_NOT_FOUND, format!("method not found: {other}"))),
        }
    }

    /// Links of tasks that were deleted or merged away. A task the app no longer knows loses its link.
    fn prune<I: Iterator<Item = io::Result<String>>>(
        &mut self,
        host: &mut Host<I>,
        out: &mut impl Write,
    ) -> Result<usize, (i64, String)> {
        let linked = store::linked_tasks(self.db()?).map_err(user)?;
        let mut workspaces: Vec<&str> = linked.iter().map(|(_, w)| w.as_str()).collect();
        workspaces.sort();
        workspaces.dedup();
        let mut known = Vec::new();
        for w in workspaces {
            let list = host.call(
                out,
                "app.tasks",
                json!({ "workspace": w, "limit": TASKS_LIMIT }),
            )?;
            known.extend(
                list["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i["id"].as_str().map(String::from)),
            );
        }
        let mut removed = 0;
        for (task, _) in linked.iter().filter(|(t, _)| !known.contains(t)) {
            if host.call(out, "app.item", json!({ "ref": task })).is_err() {
                store::unlink(self.db()?, task).map_err(user)?;
                removed += 1;
            }
        }
        Ok(removed)
    }
}

/// `items.project` always equals the project of the folder the task is in.
fn retag<I: Iterator<Item = io::Result<String>>>(
    host: &mut Host<I>,
    out: &mut impl Write,
    task: &str,
    project: Option<&str>,
) -> RpcResult {
    host.call(
        out,
        "app.update",
        json!({ "ref": task, "project": project.unwrap_or("") }),
    )
}

/// `projects.list` → `(ref, name)` of one workspace.
fn workspace_projects(list: &Value, ws: &str) -> Vec<(String, String)> {
    list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["name"] == ws)
        .flat_map(|w| w["projects"].as_array().cloned().unwrap_or_default())
        .filter_map(|p| {
            Some((
                p["ref"].as_str()?.to_string(),
                p["name"].as_str()?.to_string(),
            ))
        })
        .collect()
}

fn is_task_change(params: &Value) -> bool {
    params["kind"] == "changed" && params["data"]["scope"] == "tasks"
}

fn response(id: Value, result: RpcResult) -> Value {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    }
}

fn main() -> io::Result<()> {
    let mut host = Host {
        lines: io::stdin().lock().lines(),
        queue: VecDeque::new(),
        seq: 0,
    };
    let mut out = io::stdout().lock();
    let mut plugin = Plugin {
        db: None,
        pruned_at: None,
    };
    while let Some(msg) = host.next() {
        let Some(method) = msg["method"].as_str() else {
            continue;
        };
        let params = &msg["params"];
        let result = match method {
            "activate" => {
                Ok(json!({ "methods": METHODS, "tick": false, "page": false, "events": true }))
            }
            "call" => {
                let m = params["method"].as_str().unwrap_or_default().to_string();
                plugin.call(&mut host, &mut out, &m, &params["args"])
            }
            "event"
                if is_task_change(params)
                    && plugin.pruned_at.is_none_or(|t| t.elapsed() > PRUNE_EVERY) =>
            {
                plugin.pruned_at = Some(Instant::now());
                if let Err((_, e)) = plugin.prune(&mut host, &mut out) {
                    eprintln!("prune failed: {e}");
                }
                Ok(Value::Null)
            }
            "config_changed" | "lang_changed" | "dispose" | "event" => Ok(Value::Null),
            other => Err((METHOD_NOT_FOUND, format!("method not found: {other}"))),
        };
        if let Some(id) = msg.get("id") {
            send(&mut out, &response(id.clone(), result))?;
        }
        if method == "dispose" {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_calls_wait_for_their_answer_and_queue_requests() {
        let input = [
            r#"{"jsonrpc":"2.0","method":"event","params":{"kind":"changed","data":{"scope":"tasks"}}}"#,
            r#"{"jsonrpc":"2.0","id":"p:1","result":{"items":[]}}"#,
        ];
        let mut host = Host {
            lines: input.iter().map(|l| Ok(l.to_string())),
            queue: VecDeque::new(),
            seq: 0,
        };
        let mut out = Vec::new();
        let r = host.call(&mut out, "app.tasks", json!({})).unwrap();
        assert_eq!(r["items"], json!([]));
        let sent: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(sent["method"], "host.call");
        assert_eq!(sent["params"]["method"], "app.tasks");
        assert!(is_task_change(&host.next().unwrap()["params"]));
    }

    #[test]
    fn projects_of_one_workspace() {
        let list = json!({ "items": [
            { "name": "acme", "projects": [{ "name": "web", "ref": "acme/web" }] },
            { "name": "other", "projects": [{ "name": "x", "ref": "other/x" }] }
        ] });
        assert_eq!(
            workspace_projects(&list, "acme"),
            vec![("acme/web".to_string(), "web".to_string())]
        );
    }
}
