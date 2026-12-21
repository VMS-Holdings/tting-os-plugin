//! FAQ and reply scripts from records of the data link plugin (`records`): the model groups what people ask,
//! each group is answered only from document passages, and people edit and save the items as Markdown in a vault.
use crate::docs::answer;
use crate::docs::app::App;
use crate::docs::model::{Cite, KmsItem, Scope, Sentence, Step};
use crate::docs::util::{file_name, message};
use crate::rpc::{Rpc, lock, s, user};
use crate::util::{clip, new_id, now, write_atomic};
use serde_json::{Value, json};
use std::sync::Arc;
use std::thread;

const MAX_RECORDS: usize = 300;
const RECORD_CHARS: usize = 300;
const INPUT_CHARS: usize = 45_000;
const PASSAGES: usize = 5;

/// Objects of the data link plugin, or `available: false` when it is missing, off or refuses.
pub fn sources(app: &App) -> Value {
    match app.host.call("data", "objects", json!({})) {
        Ok(v) => {
            let objects: Vec<Value> = v["objects"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .map(|o| json!({ "id": o["id"], "name": o["name"], "rows": o["rows"] }))
                .collect();
            json!({ "available": true, "objects": objects })
        }
        Err(_) => json!({ "available": false, "objects": [] }),
    }
}

pub fn items(app: &App) -> Value {
    let list = app.store().kms_items();
    let count = |f: &dyn Fn(&KmsItem) -> bool| list.iter().filter(|i| f(i)).count();
    let job = lock(&app.kms);
    json!({
        "counts": { "faq": count(&|i| i.kind == "faq"), "script": count(&|i| i.kind == "script"), "draft": count(&|i| i.status == "draft"),
                    "saved": count(&|i| i.status == "saved"), "no_evidence": count(&|i| i.status == "no_evidence") },
        "job": { "running": job.running, "error": job.error, "object": job.object },
        "items": list.iter().map(|i| json!({
            "id": i.id, "kind": i.kind, "object": i.object, "object_name": i.object_name, "title": i.title, "answer": i.answer,
            "steps": i.steps, "citations": i.citations, "records": i.records, "status": i.status, "saved_path": i.saved_path,
            "edited": i.edited, "task_ref": i.task_ref, "at": i.at, "text": answer::marked(&i.answer),
        })).collect::<Vec<_>>(),
    })
}

struct Records {
    object_id: String,
    object_name: String,
    keys: Vec<String>,
    lines: Vec<String>,
}

/// Record text the model reads: the key and text or category fields, numbered from 1.
fn records(app: &App, object: &str, filters: &Value, q: &str) -> Result<Records, String> {
    let objects = app.host.call("data", "objects", json!({}))?;
    let o = objects["objects"]
        .as_array()
        .and_then(|l| {
            l.iter()
                .find(|o| o["id"].as_str() == Some(object) || o["name"].as_str() == Some(object))
                .cloned()
        })
        .ok_or("error.no_object")?;
    let key = o["key"].as_str().unwrap_or_default().to_string();
    let mut columns: Vec<String> = o["properties"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|p| matches!(p["kind"].as_str(), Some("text") | Some("category")))
        .filter_map(|p| p["column"].as_str().map(String::from))
        .collect();
    if !key.is_empty() && !columns.contains(&key) {
        columns.insert(0, key.clone());
    }
    let mut args = json!({ "object": o["id"], "limit": MAX_RECORDS });
    if columns.len() > 1 {
        args["columns"] = json!(columns);
    }
    if filters.is_array() {
        args["filters"] = filters.clone();
    }
    if !q.is_empty() {
        args["q"] = json!(q);
    }
    let r = app.host.call("data", "records", args)?;
    let mut lines = vec![];
    let mut keys = vec![];
    let mut used = 0;
    for (i, row) in r["rows"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let Some(map) = row.as_object() else { continue };
        let text: Vec<String> = map
            .iter()
            .filter(|(k, v)| **k != key && !v.is_null() && v.as_str() != Some(""))
            .map(|(k, v)| {
                format!(
                    "{k}: {}",
                    v.as_str()
                        .map(String::from)
                        .unwrap_or_else(|| v.to_string())
                )
            })
            .collect();
        let line = format!("[{}] {}", i + 1, clip(&text.join("; "), RECORD_CHARS));
        used += line.len();
        if used > INPUT_CHARS {
            break;
        }
        keys.push(
            map.get(&key)
                .map(|v| {
                    v.as_str()
                        .map(String::from)
                        .unwrap_or_else(|| v.to_string())
                })
                .unwrap_or_default(),
        );
        lines.push(line);
    }
    if lines.is_empty() {
        return Err("error.no_records".into());
    }
    Ok(Records {
        object_id: o["id"].as_str().unwrap_or_default().to_string(),
        object_name: o["name"].as_str().unwrap_or_default().to_string(),
        keys,
        lines,
    })
}

pub fn generate(app: &Arc<App>, a: &Value) -> Rpc {
    let object = s(a, "object");
    if object.is_empty() {
        return Err(user("error.no_object"));
    }
    let kinds: Vec<String> = match a["kinds"].as_array() {
        Some(k) => k
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        None => match s(a, "kind").as_str() {
            "faq" => vec!["faq".into()],
            "script" => vec!["script".into()],
            _ => vec!["faq".into(), "script".into()],
        },
    };
    let faq = kinds.iter().any(|k| k == "faq");
    let script = kinds.iter().any(|k| k == "script");
    if !faq && !script {
        return Err(user("error.bad_kind"));
    }
    {
        let mut job = lock(&app.kms);
        if job.running {
            return Err(user("error.busy"));
        }
        *job = crate::docs::app::KmsJob {
            running: true,
            error: None,
            object: Some(object.clone()),
        };
    }
    let app = app.clone();
    let filters = a["filters"].clone();
    let q = s(a, "q");
    let scopes = a["scopes"].clone();
    thread::spawn(move || {
        let r = run(&app, &object, &filters, &q, faq, script, &scopes);
        let mut job = lock(&app.kms);
        job.running = false;
        match r {
            Ok(n) => {
                drop(job);
                app.host
                    .notice("notice.kms_done", json!({ "count": n }), "info");
            }
            Err(e) => {
                job.error = Some(e);
                drop(job);
                app.host.notice("notice.kms_failed", json!({}), "error");
            }
        }
    });
    Ok(json!({ "started": true }))
}

fn run(
    app: &App,
    object: &str,
    filters: &Value,
    q: &str,
    faq: bool,
    script: bool,
    scopes: &Value,
) -> Result<usize, String> {
    let rec = records(app, object, filters, q)?;
    let lang = app.lang();
    let input = json!({ "object": rec.object_name, "records": rec.lines });
    let grouped = app
        .host
        .model_json(
            &app.model(),
            &answer::group_system(&lang, faq, script),
            &input,
            &answer::group_schema(),
            150,
        )
        .map_err(|_| "error.model".to_string())?;
    let scope_ids = app.enabled_scopes(scopes);
    let mut made = vec![];
    for g in grouped["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let kind = g["kind"].as_str().unwrap_or("faq");
        if (kind == "faq" && !faq)
            || (kind == "script" && !script)
            || (kind != "faq" && kind != "script")
        {
            continue;
        }
        let title = clip(g["title"].as_str().unwrap_or_default(), 200);
        if title.is_empty() {
            continue;
        }
        let mut idx: Vec<usize> = g["records"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(Value::as_u64)
            .map(|n| n as usize)
            .filter(|n| *n >= 1 && *n <= rec.lines.len())
            .collect();
        idx.sort();
        idx.dedup();
        made.push(KmsItem {
            id: new_id(),
            kind: kind.into(),
            object: rec.object_id.clone(),
            object_name: rec.object_name.clone(),
            title,
            records: idx.len(),
            record_keys: idx
                .iter()
                .take(30)
                .map(|i| rec.keys[i - 1].clone())
                .collect(),
            query: clip(g["query"].as_str().unwrap_or_default(), 200),
            status: "draft".into(),
            at: now(),
            ..Default::default()
        });
    }
    write(app, &mut made, &scope_ids)?;
    // New drafts replace the earlier unsaved ones of the same object; saved and edited items stay.
    let store = app.store();
    for old in store
        .kms_items()
        .into_iter()
        .filter(|i| i.object == rec.object_id && i.status != "saved" && !i.edited)
    {
        let _ = store.delete_kms(&old.id);
    }
    for item in &made {
        store.put_kms(item).map_err(|e| e.to_string())?;
    }
    Ok(made.len())
}

/// Finds passages for each item and asks the model to write it from them. Items without passages get `no_evidence`.
fn write(app: &App, items: &mut [KmsItem], scopes: &[String]) -> Result<(), String> {
    let mut asks = vec![];
    let mut given: Vec<Vec<Cite>> = vec![];
    for (i, item) in items.iter_mut().enumerate() {
        let (cites, _, _) = app.gather(
            &format!("{} {}", item.title, item.query),
            scopes,
            PASSAGES,
            false,
        );
        if cites.is_empty() {
            item.status = "no_evidence".into();
            item.answer.clear();
            item.steps.clear();
            item.citations.clear();
        } else {
            asks.push(json!({ "index": i, "kind": item.kind, "title": item.title, "passages": answer::passages(&cites) }));
        }
        given.push(cites);
    }
    if asks.is_empty() {
        return Ok(());
    }
    let v = app
        .host
        .model_json(
            &app.model(),
            &answer::write_system(&app.lang()),
            &json!({ "items": asks }),
            &answer::write_schema(),
            180,
        )
        .map_err(|_| "error.model".to_string())?;
    let mut answered = vec![false; items.len()];
    for w in v["items"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let Some(i) = w["index"]
            .as_u64()
            .map(|n| n as usize)
            .filter(|i| *i < items.len())
        else {
            continue;
        };
        if given[i].is_empty() || !w["found"].as_bool().unwrap_or(true) {
            continue;
        }
        let item = &mut items[i];
        if item.kind == "script" {
            let steps: Vec<Step> = serde_json::from_value(w["steps"].clone()).unwrap_or_default();
            let (steps, used) = answer::renumber_steps(&steps, &given[i]);
            if steps.is_empty() {
                continue;
            }
            item.steps = steps;
            item.citations = used;
        } else {
            let sentences: Vec<Sentence> =
                serde_json::from_value(w["answer"].clone()).unwrap_or_default();
            let (paras, used) = answer::renumber(&[sentences], &given[i]);
            let Some(first) = paras.into_iter().next() else {
                continue;
            };
            item.answer = first;
            item.citations = used;
        }
        item.status = "draft".into();
        answered[i] = true;
    }
    for (i, item) in items.iter_mut().enumerate() {
        if !answered[i] {
            item.status = "no_evidence".into();
            item.answer.clear();
            item.steps.clear();
            item.citations.clear();
        }
    }
    Ok(())
}

pub fn regenerate(app: &Arc<App>, id: &str) -> Rpc {
    let item = app.store().kms_item(id).ok_or(user("error.no_item"))?;
    {
        let mut job = lock(&app.kms);
        if job.running {
            return Err(user("error.busy"));
        }
        *job = crate::docs::app::KmsJob {
            running: true,
            error: None,
            object: Some(item.object.clone()),
        };
    }
    let app = app.clone();
    thread::spawn(move || {
        let scopes = app.enabled_scopes(&Value::Null);
        let mut list = [item];
        let r = write(&app, &mut list, &scopes).and_then(|_| {
            list[0].at = now();
            list[0].edited = false;
            app.store().put_kms(&list[0])
        });
        let mut job = lock(&app.kms);
        job.running = false;
        job.error = r.err();
    });
    Ok(json!({ "started": true }))
}

/// People's edits: `title`, `text` with `[n]` markers for a FAQ, `steps: [{ label, text }]` for a script.
pub fn update(app: &App, id: &str, a: &Value) -> Rpc {
    let store = app.store();
    let mut item = store.kms_item(id).ok_or(user("error.no_item"))?;
    let max = item.citations.len();
    if let Some(t) = a["title"]
        .as_str()
        .map(|t| clip(t, 200))
        .filter(|t| !t.is_empty())
    {
        item.title = t;
    }
    if let Some(text) = a["text"].as_str() {
        item.answer = answer::parse_marked(text, max);
    }
    if let Some(steps) = a["steps"].as_array() {
        item.steps = steps
            .iter()
            .filter_map(|st| {
                let label = clip(st["label"].as_str().unwrap_or_default(), 40);
                let parsed = answer::parse_marked(st["text"].as_str().unwrap_or_default(), max);
                let text = parsed
                    .iter()
                    .map(|p| p.text.clone())
                    .collect::<Vec<_>>()
                    .join(" ");
                let cites = parsed.iter().flat_map(|p| p.cites.clone()).fold(
                    vec![],
                    |mut acc: Vec<usize>, n| {
                        if !acc.contains(&n) {
                            acc.push(n);
                        }
                        acc
                    },
                );
                (!text.is_empty()).then_some(Step { label, text, cites })
            })
            .collect();
    }
    item.edited = true;
    if item.status == "saved" || item.status == "no_evidence" {
        item.status = "draft".into();
    }
    store.put_kms(&item).map_err(|e| (-32603, e))?;
    Ok(json!(item))
}

/// Makes one task from an item with `app.capture` (`tasks:write`): the title, then the answer or the steps.
pub fn to_task(app: &App, id: &str) -> Rpc {
    let store = app.store();
    let mut item = store.kms_item(id).ok_or(user("error.no_item"))?;
    if item.task_ref.is_some() {
        return Ok(json!(item));
    }
    let r = app
        .host
        .app("app.capture", crate::util::capture_args(&task_text(&item)))
        .map_err(|_| user("error.task_failed"))?;
    let task = r["ref"]
        .as_str()
        .or(r["id"].as_str())
        .or(r["item"]["ref"].as_str())
        .unwrap_or("made");
    item.task_ref = Some(task.to_string());
    store.put_kms(&item).map_err(|e| (-32603, e))?;
    Ok(json!(item))
}

fn task_text(item: &KmsItem) -> String {
    let body: Vec<String> = if item.kind == "script" {
        item.steps
            .iter()
            .map(|s| {
                if s.label.is_empty() {
                    s.text.clone()
                } else {
                    format!("{}: {}", s.label, s.text)
                }
            })
            .collect()
    } else {
        vec![
            item.answer
                .iter()
                .map(|s| s.text.clone())
                .collect::<Vec<_>>()
                .join(" "),
        ]
    };
    format!("{}\n{}", item.title, body.join("\n"))
}

fn loc_text(app: &App, loc: &str) -> String {
    let dir = app.env().dir;
    let lang = app.lang();
    if let Some(p) = loc.strip_prefix("p:") {
        return message(&dir, &lang, "loc.page", &[("n", p.to_string())]);
    }
    if let Some(r) = loc.strip_prefix("r:") {
        let (from, to) = r.split_once('-').unwrap_or((r, r));
        return message(
            &dir,
            &lang,
            "loc.rows",
            &[("from", from.to_string()), ("to", to.to_string())],
        );
    }
    loc.to_string()
}

/// The Markdown file of one item.
pub fn markdown(app: &App, item: &KmsItem) -> String {
    let dir = app.env().dir;
    let lang = app.lang();
    let mut out = format!("# {}\n\n", item.title);
    if item.kind == "script" {
        for st in &item.steps {
            let marks: String = st.cites.iter().map(|n| format!("[{n}]")).collect();
            out.push_str(&format!("- **{}**: {}{}\n", st.label, st.text, marks));
        }
    } else {
        out.push_str(&answer::marked(&item.answer));
        out.push('\n');
    }
    out.push_str("\n---\n\n");
    let kind = message(
        &dir,
        &lang,
        if item.kind == "script" {
            "kind.script"
        } else {
            "kind.faq"
        },
        &[],
    );
    out.push_str(&format!(
        "- {}: {kind}\n",
        message(&dir, &lang, "md.kind", &[])
    ));
    out.push_str(&format!(
        "- {}\n",
        message(
            &dir,
            &lang,
            "md.records",
            &[
                ("object", item.object_name.clone()),
                ("count", item.records.to_string())
            ]
        )
    ));
    for c in &item.citations {
        let loc = loc_text(app, &c.loc);
        let loc = if loc.is_empty() {
            String::new()
        } else {
            format!(" ({loc})")
        };
        out.push_str(&format!("- [{}] {}{loc}\n", c.n, c.rel));
    }
    out
}

/// Writes drafts (or the given ids) to `<save_vault>/<save_folder>/` and makes sure that folder is a scope so the
/// saved files are indexed too.
pub fn save(app: &Arc<App>, a: &Value) -> Rpc {
    let env = app.env();
    let vault = env.config["save_vault"]
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or("default")
        .to_string();
    let root = env
        .vaults
        .get(&vault)
        .cloned()
        .ok_or(user("error.no_vault"))?;
    let folder =
        crate::docs::index::safe_folder(env.config["save_folder"].as_str().unwrap_or("FAQ"))
            .ok_or(user("error.bad_folder"))?;
    let folder = folder.to_string_lossy().replace('\\', "/");
    let folder = if folder.is_empty() {
        "FAQ".to_string()
    } else {
        folder
    };
    let store = app.store();
    let ids: Vec<String> = match a["ids"].as_array() {
        Some(ids) => ids
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        None if !s(a, "id").is_empty() => vec![s(a, "id")],
        None => store
            .kms_items()
            .into_iter()
            .filter(|i| i.status == "draft")
            .map(|i| i.id)
            .collect(),
    };
    let mut saved = 0;
    for id in ids {
        let Some(mut item) = store.kms_item(&id) else {
            continue;
        };
        if item.status == "no_evidence" {
            continue;
        }
        let sub = message(
            &env.dir,
            &app.lang(),
            if item.kind == "script" {
                "kind.script_folder"
            } else {
                "kind.faq_folder"
            },
            &[],
        );
        let rel = format!("{folder}/{}/{}.md", file_name(&sub), file_name(&item.title));
        // A renamed item leaves its old file; a new title gets a new file.
        write_atomic(&root.join(&rel), markdown(app, &item).as_bytes())
            .map_err(|_| user("error.write"))?;
        item.status = "saved".into();
        item.saved_path = Some(format!("{vault}/{rel}"));
        store.put_kms(&item).map_err(|e| (-32603, e))?;
        saved += 1;
    }
    let known = store.scopes().into_iter().find(|x| {
        x.kind == "vault"
            && x.vault.as_deref() == Some(&vault)
            && x.folder.as_deref() == Some(&folder)
    });
    let scope = match known {
        Some(sc) => sc.id,
        None => {
            let sc = Scope {
                id: new_id(),
                kind: "vault".into(),
                vault: Some(vault.clone()),
                folder: Some(folder.clone()),
                name: folder.clone(),
                enabled: true,
                status: "pending".into(),
                added_at: now(),
                ..Default::default()
            };
            store.put_scope(&sc).map_err(|e| (-32603, e))?;
            sc.id
        }
    };
    if saved > 0 {
        app.start_index(Some(scope), false);
    }
    Ok(json!({ "saved": saved, "folder": format!("{vault}/{folder}") }))
}
