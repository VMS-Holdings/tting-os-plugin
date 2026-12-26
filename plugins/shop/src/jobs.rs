//! What runs by itself. A job that is off does nothing until a person presses the button.
use crate::app::App;
use crate::rpc::{Out, Rpc, user};
use crate::util::{local, now, read_time, today};
use crate::{buyers, collect, db, fx, inquiries, pool, sell};
use chrono::{Local, Timelike, Utc};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

/// In the order of the sections. The second value: `every <minutes>`, `at <local time>`, or what it follows.
pub const JOBS: [(&str, &str); 15] = [
    ("collect.new", "own"),
    ("collect.same", "after"),
    ("collect.image", "after"),
    ("pool.reread", "every 60"),
    ("pool.next", "after"),
    ("pool.write", "after"),
    ("sell.price", "after"),
    ("sell.halt", "after"),
    ("sell.orders", "every 15"),
    ("sell.way", "after"),
    ("buyers.group", "after"),
    ("buyers.erase", "at 00:00"),
    ("inquiries.pull", "every 5"),
    ("inquiries.draft", "after"),
    ("base.fx", "at 09:00"),
];

pub fn is_on(c: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(db::one(c, "SELECT is_on FROM jobs WHERE id = ?1", [id], |r| r.get(0))?.unwrap_or(true))
}

pub fn done(c: &Connection, id: &str, result: &Value, error: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO jobs (id, last_at, result, error) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (id) DO UPDATE SET last_at = excluded.last_at, result = excluded.result, error = excluded.error",
        (id, now(), result.to_string(), error),
    )?;
    Ok(())
}

pub fn rows(app: &App, c: &Connection) -> rusqlite::Result<Vec<Value>> {
    JOBS.iter()
        .map(|(id, when)| {
            let row = db::one(c, "SELECT is_on, last_at, result, error FROM jobs WHERE id = ?1", [id], |r| {
                Ok((r.get::<_, bool>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
            })?
            .unwrap_or((true, None, "{}".into(), String::new()));
            Ok(json!({ "id": id, "part": id.split('.').next(), "when": when, "on": row.0, "last_at": row.1.as_deref().map(local),
                "result": serde_json::from_str::<Value>(&row.2).unwrap_or(Value::Null), "error": row.3, "busy": app.is_busy(&format!("job.{id}")) }))
        })
        .collect()
}

/// Runs a job now and keeps what it did. Jobs that follow another one run with it.
pub fn run(app: &Arc<App>, id: &str) -> Rpc {
    let Some(_hold) = app.hold(&format!("job.{id}")) else {
        return Err(user("error.busy"));
    };
    let result = match id {
        "collect.new" => {
            let c = app.db()?;
            let ids = db::all(&c, "SELECT id FROM sources WHERE kind <> 'file' AND is_on = 1", [], |r| r.get::<_, String>(0))?;
            drop(c);
            run_sources(app, &ids)
        }
        "collect.same" | "collect.image" => Ok(json!({})),
        "pool.reread" => reread(app),
        "pool.next" => reread(app),
        "pool.write" => pool::write_texts(app, None).map(|n| json!({ "n": n })),
        "sell.price" => sell::prices(app).map(|n| json!({ "n": n })),
        "sell.halt" => sell::halt_sold_out(app).map(|n| json!({ "n": n })),
        "sell.orders" => sell::collect_all(app),
        "sell.way" => sell::decide_all(app).map(|n| json!({ "n": n })),
        "buyers.group" => buyers::pairs_count(app).map(|n| json!({ "n": n })),
        "buyers.erase" => buyers::erase_old(app).map(|n| json!({ "n": n })),
        "inquiries.pull" => inquiries::pull_all(app),
        "inquiries.draft" => inquiries::draft_all(app).map(|n| json!({ "n": n })),
        "base.fx" => read_fx(app).map(|n| json!({ "n": n })),
        _ => return Err(user("error.gone")),
    };
    let c = app.db()?;
    match &result {
        Ok(v) => done(&c, id, v, v["error"].as_str().unwrap_or_default())?,
        Err(e) => done(&c, id, &json!({}), &e.1)?,
    }
    result
}

/// Does work that follows something, unless its job is off, in the background.
pub fn after(app: &Arc<App>, id: &'static str, f: impl FnOnce(&Arc<App>) -> Rpc + Send + 'static) {
    let app = app.clone();
    std::thread::spawn(move || {
        let Ok(c) = app.db() else { return };
        if !is_on(&c, id).unwrap_or(false) {
            return;
        }
        drop(c);
        let Some(_hold) = app.hold(&format!("job.{id}")) else {
            return;
        };
        let r = f(&app);
        if let Ok(c) = app.db() {
            let _ = match r {
                Ok(v) => done(&c, id, &v, ""),
                Err(e) => done(&c, id, &json!({}), &e.1),
            };
        }
    });
}

pub fn run_sources(app: &Arc<App>, ids: &[String]) -> Rpc {
    let (mut new, mut same, mut ask, mut error) = (0, 0, 0, String::new());
    for id in ids {
        match collect::run(app, id) {
            Ok(g) => {
                new += g.new;
                same += g.same;
                ask += g.ask;
                if !g.error.is_empty() {
                    error = g.error;
                }
            }
            Err(e) => error = e.1,
        }
    }
    let c = app.db()?;
    done(&c, "collect.new", &json!({ "n": new }), &error)?;
    for (id, n) in [("collect.same", same), ("collect.image", ask)] {
        if is_on(&c, id)? {
            done(&c, id, &json!({ "n": n }), "")?;
        }
    }
    Ok(json!({ "n": new, "error": error }))
}

fn reread(app: &Arc<App>) -> Rpc {
    let r = pool::reread(app, None)?;
    let c = app.db()?;
    done(&c, "pool.reread", &json!({ "n": r.price, "read": r.read }), &r.error)?;
    if is_on(&c, "pool.next")? {
        done(&c, "pool.next", &json!({ "n": r.next }), "")?;
    }
    drop(c);
    sell::settle(app)?;
    Ok(json!({ "n": r.price, "read": r.read, "error": r.error }))
}

pub fn read_fx(app: &App) -> Out<usize> {
    let c = app.db()?;
    let base = app.base(&c)?;
    let n = fx::read(&c, &*app.http, &base)?;
    costs_changed(app)?;
    Ok(n)
}

/// After a price, a fee or a rate changed: works out the prices nobody typed.
pub fn costs_changed(app: &App) -> Out<()> {
    let c = app.db()?;
    if is_on(&c, "sell.price")? {
        let n = sell::prices(app)?;
        if n > 0 {
            done(&c, "sell.price", &json!({ "n": n }), "")?;
        }
    }
    Ok(())
}

fn due(when: &str, last: Option<&str>) -> bool {
    let last = last.and_then(read_time);
    if let Some(m) = when.strip_prefix("every ").and_then(|m| m.parse::<i64>().ok()) {
        return last.is_none_or(|t| Utc::now() - t >= chrono::Duration::minutes(m) - chrono::Duration::seconds(20));
    }
    let Some((h, m)) = when.strip_prefix("at ").and_then(|t| t.split_once(':')) else {
        return false;
    };
    let at = h.parse::<u32>().unwrap_or(0) * 60 + m.parse::<u32>().unwrap_or(0);
    let clock = Local::now();
    let today_done = last.is_some_and(|t| {
        let t = t.with_timezone(&Local);
        t.format("%Y-%m-%d").to_string() == today() && t.hour() * 60 + t.minute() >= at
    });
    clock.hour() * 60 + clock.minute() >= at && !today_done
}

/// Every minute: starts what is due.
pub fn tick(app: &Arc<App>) {
    app.sweep();
    let Ok(c) = app.db() else { return };
    let mut work = vec![];
    for (id, when) in JOBS {
        let (on, last, failed) = db::one(&c, "SELECT is_on, last_at, error <> '' FROM jobs WHERE id = ?1", [id], |r| {
            Ok((r.get::<_, bool>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, bool>(2)?))
        })
        .ok()
        .flatten()
        .unwrap_or((true, None, false));
        // A daily job that failed is tried again within the day.
        let retry = failed && when.starts_with("at ") && due("every 30", last.as_deref());
        if on && (retry || due(when, last.as_deref())) {
            work.push(id);
        }
    }
    let mut sources = vec![];
    if is_on(&c, "collect.new").unwrap_or(false) {
        for (id, every, last) in db::all(&c, "SELECT id, every, last_at FROM sources WHERE is_on = 1 AND kind <> 'file'", [], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
        })
        .unwrap_or_default()
        {
            let when = match every.as_str() {
                "hour" => "every 60".to_string(),
                "hand" => continue,
                t => format!("at {t}"),
            };
            if due(&when, last.as_deref()) {
                sources.push(id);
            }
        }
    }
    drop(c);
    if !sources.is_empty() {
        let app = app.clone();
        std::thread::spawn(move || run_sources(&app, &sources));
    }
    for id in work {
        let app = app.clone();
        std::thread::spawn(move || {
            if let Err(e) = run(&app, id) {
                eprintln!("{id}: {}", e.1);
            }
        });
    }
}

impl App {
    /// Work for a button. The app waits two minutes for an answer, so longer work goes on by itself after `{running}`.
    pub fn within(self: Arc<Self>, f: impl FnOnce(&Arc<App>) -> Rpc + Send + 'static) -> Rpc {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = f(&self);
            let _ = tx.send(r);
        });
        match rx.recv_timeout(Duration::from_secs(100)) {
            Ok(r) => r,
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(json!({ "running": true })),
            Err(_) => Err(user("error.failed")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::ago;

    #[test]
    fn starts_only_what_is_due() {
        assert!(due("every 15", None));
        assert!(due("every 15", Some(&ago(chrono::Duration::minutes(15)))));
        assert!(!due("every 15", Some(&ago(chrono::Duration::minutes(3)))));
        assert!(!due("after", None));
        assert!(due("at 00:00", Some(&ago(chrono::Duration::days(1)))));
        assert!(!due("at 00:00", Some(&now())));
    }
}
