//! The four `window_*` tables in the plugin's own SQLite file. Tasks live in the app; only their ids are kept here.
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub const PROJECT: &str = "project";
pub const DEFAULT_KIND: &str = "folder";
pub const DESKTOP: &str = "desktop";
const NAME_MAX: usize = 120;

/// A mistake the person can fix; the host shows the message as it is.
#[derive(Debug)]
pub struct UserError(pub String);

pub type Result<T> = std::result::Result<T, UserError>;

fn db(e: rusqlite::Error) -> UserError {
    UserError(e.to_string())
}

pub fn open(path: &str) -> Result<Connection> {
    let c = Connection::open(path).map_err(db)?;
    c.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(db)?;
    c.execute_batch("PRAGMA foreign_keys = ON;").map_err(db)?;
    Ok(c)
}

fn now(c: &Connection) -> Result<i64> {
    c.query_row(
        "SELECT CAST(unixepoch('subsec') * 1000 AS INTEGER)",
        [],
        |r| r.get(0),
    )
    .map_err(db)
}

/// UUIDv7: 48-bit milliseconds, then random bits with the version and variant set.
fn new_id(c: &Connection) -> Result<String> {
    let ms = now(c)? as u64;
    let rand: Vec<u8> = c
        .query_row("SELECT randomblob(10)", [], |r| r.get(0))
        .map_err(db)?;
    let hex: String = rand.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{:08x}-{:04x}-7{}-{:x}{}-{}",
        ms >> 16,
        ms & 0xffff,
        &hex[0..3],
        8 | (rand[2] & 0x3),
        &hex[5..8],
        &hex[8..20]
    ))
}

fn clean_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > NAME_MAX {
        return Err(UserError("name".into()));
    }
    Ok(n.to_string())
}

fn conflict(e: rusqlite::Error) -> UserError {
    match e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            UserError("duplicate".into())
        }
        other => db(other),
    }
}

#[derive(Debug, Clone)]
pub struct Folder {
    pub workspace: String,
    pub project: Option<String>,
    pub parent_id: Option<String>,
    pub kind: String,
    pub archived: bool,
}

pub fn folder(c: &Connection, id: &str) -> Result<Folder> {
    c.query_row(
        "SELECT workspace, project, parent_id, kind, archived_at IS NOT NULL FROM window_folders WHERE id = ?1",
        [id],
        |r| {
            Ok(Folder {
                workspace: r.get(0)?,
                project: r.get(1)?,
                parent_id: r.get(2)?,
                kind: r.get(3)?,
                archived: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(db)?
    .ok_or_else(|| UserError("not_found".into()))
}

fn rows(c: &Connection, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Value>> {
    let mut st = c.prepare(sql).map_err(db)?;
    let names: Vec<String> = st.column_names().map(|s| s.to_string()).collect();
    let out = st
        .query_map(p, |r| {
            let mut o = serde_json::Map::new();
            for (i, n) in names.iter().enumerate() {
                let v = match r.get_ref(i)? {
                    rusqlite::types::ValueRef::Null => Value::Null,
                    rusqlite::types::ValueRef::Integer(x) => json!(x),
                    rusqlite::types::ValueRef::Real(x) => json!(x),
                    rusqlite::types::ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                    rusqlite::types::ValueRef::Blob(_) => Value::Null,
                };
                o.insert(n.clone(), v);
            }
            Ok(Value::Object(o))
        })
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    Ok(out)
}

pub fn tree(c: &Connection, ws: &str) -> Result<Value> {
    Ok(json!({
        "kinds": rows(c, "SELECT id, name, emoji, workspace IS NULL AS preset FROM window_folder_kinds WHERE workspace IS NULL OR workspace = ?1 ORDER BY sort, name", &[&ws])?,
        "folders": rows(c, "SELECT id, project, parent_id, kind, name, emoji, archived_at, created_at, updated_at FROM window_folders WHERE workspace = ?1 ORDER BY name", &[&ws])?,
        "links": rows(c, "SELECT t.task_id, t.folder_id FROM window_task_folders t JOIN window_folders f ON f.id = t.folder_id WHERE f.workspace = ?1", &[&ws])?,
        "cells": rows(c, "SELECT container, entry, cell_x AS x, cell_y AS y FROM window_icon_cells WHERE workspace = ?1", &[&ws])?,
    }))
}

/// One project folder per Settings project, at the top. Gone projects are archived, renamed ones come back.
pub fn sync_projects(c: &mut Connection, ws: &str, projects: &[(String, String)]) -> Result<()> {
    let tx = c.transaction().map_err(db)?;
    let existing: Vec<(String, String, bool)> = {
        let mut st = tx
            .prepare("SELECT id, project, archived_at IS NOT NULL FROM window_folders WHERE workspace = ?1 AND kind = 'project'")
            .map_err(db)?;
        st.query_map([ws], |r| {
            Ok((
                r.get(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get(2)?,
            ))
        })
        .map_err(db)?
        .collect::<std::result::Result<_, _>>()
        .map_err(db)?
    };
    for (pref, name) in projects {
        match existing.iter().find(|(_, p, _)| p == pref) {
            Some((id, _, true)) => {
                tx.execute(
                    "UPDATE window_folders SET archived_at = NULL WHERE id = ?1",
                    [id],
                )
                .map_err(db)?;
            }
            Some(_) => {}
            None => {
                let id = new_id(&tx)?;
                tx.execute(
                    "INSERT INTO window_folders (id, workspace, project, parent_id, kind, name) VALUES (?1, ?2, ?3, NULL, 'project', ?4)",
                    params![id, ws, pref, name],
                )
                .map_err(conflict)?;
            }
        }
    }
    for (id, p, archived) in &existing {
        if !archived && !projects.iter().any(|(r, _)| r == p) {
            tx.execute(
                "UPDATE window_folders SET archived_at = CAST(unixepoch('subsec') * 1000 AS INTEGER) WHERE id = ?1",
                [id],
            )
            .map_err(db)?;
        }
    }
    tx.commit().map_err(db)
}

fn kind_exists(c: &Connection, ws: &str, kind: &str) -> Result<bool> {
    c.query_row(
        "SELECT count(*) FROM window_folder_kinds WHERE id = ?1 AND (workspace IS NULL OR workspace = ?2)",
        params![kind, ws],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(db)
}

pub fn create_folder(
    c: &Connection,
    ws: &str,
    parent: Option<&str>,
    kind: &str,
    name: &str,
    emoji: Option<&str>,
) -> Result<String> {
    if kind == PROJECT || !kind_exists(c, ws, kind)? {
        return Err(UserError("kind".into()));
    }
    let project = match parent {
        Some(p) => {
            let f = folder(c, p)?;
            if f.workspace != ws || f.archived {
                return Err(UserError("parent".into()));
            }
            f.project
        }
        None => None,
    };
    let id = new_id(c)?;
    c.execute(
        "INSERT INTO window_folders (id, workspace, project, parent_id, kind, name, emoji) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![id, ws, project, parent, kind, clean_name(name)?, emoji.filter(|e| !e.is_empty())],
    )
    .map_err(conflict)?;
    Ok(id)
}

pub struct FolderPatch<'a> {
    pub name: Option<&'a str>,
    /// `Some(None)` goes back to the kind's emoji.
    pub emoji: Option<Option<&'a str>>,
    pub kind: Option<&'a str>,
}

pub fn update_folder(c: &Connection, id: &str, p: &FolderPatch) -> Result<()> {
    let f = folder(c, id)?;
    let is_project = f.kind == PROJECT;
    if is_project && (p.name.is_some() || p.kind.is_some()) {
        return Err(UserError("project_in_settings".into()));
    }
    if let Some(k) = p.kind
        && (k == PROJECT || !kind_exists(c, &f.workspace, k)?)
    {
        return Err(UserError("kind".into()));
    }
    let name = p.name.map(clean_name).transpose()?;
    c.execute(
        "UPDATE window_folders SET name = coalesce(?2, name), kind = coalesce(?3, kind),
           emoji = CASE WHEN ?4 THEN ?5 ELSE emoji END,
           updated_at = CAST(unixepoch('subsec') * 1000 AS INTEGER) WHERE id = ?1",
        params![
            id,
            name,
            p.kind,
            p.emoji.is_some(),
            p.emoji.flatten().filter(|e| !e.is_empty())
        ],
    )
    .map_err(conflict)?;
    Ok(())
}

/// The folder and every folder under it.
fn subtree(c: &Connection, id: &str) -> Result<Vec<String>> {
    let mut st = c
        .prepare(
            "WITH RECURSIVE sub(id) AS (SELECT ?1 UNION ALL SELECT f.id FROM window_folders f JOIN sub ON f.parent_id = sub.id)
             SELECT id FROM sub",
        )
        .map_err(db)?;
    st.query_map([id], |r| r.get(0))
        .map_err(db)?
        .collect::<std::result::Result<_, _>>()
        .map_err(db)
}

pub struct Moved {
    pub project: Option<String>,
    /// Tasks whose `items.project` must follow the folder.
    pub tasks: Vec<String>,
}

pub fn move_folder(c: &mut Connection, id: &str, parent: Option<&str>) -> Result<Moved> {
    let f = folder(c, id)?;
    if f.kind == PROJECT {
        return Err(UserError("project_top".into()));
    }
    let project = match parent {
        Some(p) => {
            let to = folder(c, p)?;
            if to.workspace != f.workspace || to.archived || subtree(c, id)?.iter().any(|x| x == p)
            {
                return Err(UserError("into_self".into()));
            }
            to.project
        }
        None => None,
    };
    let tx = c.transaction().map_err(db)?;
    let ids = subtree(&tx, id)?;
    tx.execute(
        "UPDATE window_folders SET parent_id = ?2, updated_at = CAST(unixepoch('subsec') * 1000 AS INTEGER) WHERE id = ?1",
        params![id, parent],
    )
    .map_err(conflict)?;
    let mut tasks = Vec::new();
    if project != f.project {
        for x in &ids {
            tx.execute(
                "UPDATE window_folders SET project = ?2 WHERE id = ?1",
                params![x, project],
            )
            .map_err(conflict)?;
        }
        let mut st = tx
            .prepare("SELECT task_id FROM window_task_folders WHERE folder_id = ?1")
            .map_err(db)?;
        for x in &ids {
            for t in st.query_map([x], |r| r.get::<_, String>(0)).map_err(db)? {
                tasks.push(t.map_err(db)?);
            }
        }
    }
    let container = format!("folder:{id}");
    tx.execute(
        "DELETE FROM window_icon_cells WHERE entry = ?1 AND container != ?2",
        params![
            container,
            parent.map_or(DESKTOP.to_string(), |p| format!("folder:{p}"))
        ],
    )
    .map_err(db)?;
    tx.commit().map_err(db)?;
    Ok(Moved { project, tasks })
}

/// `None` puts the task back on the desktop. Returns the project the task must have.
pub fn place_task(c: &Connection, task: &str, to: Option<&str>) -> Result<Option<String>> {
    match to {
        Some(f) => {
            let dest = folder(c, f)?;
            if dest.archived {
                return Err(UserError("parent".into()));
            }
            c.execute(
                "INSERT INTO window_task_folders (task_id, folder_id) VALUES (?1, ?2)
                 ON CONFLICT (task_id) DO UPDATE SET folder_id = excluded.folder_id",
                params![task, f],
            )
            .map_err(db)?;
            Ok(dest.project)
        }
        None => {
            unlink(c, task)?;
            Ok(None)
        }
    }
}

pub fn unlink(c: &Connection, task: &str) -> Result<()> {
    c.execute("DELETE FROM window_task_folders WHERE task_id = ?1", [task])
        .map_err(db)?;
    c.execute(
        "DELETE FROM window_icon_cells WHERE entry = ?1",
        [format!("task:{task}")],
    )
    .map_err(db)?;
    Ok(())
}

/// A restored task goes back to its folder; when that folder is gone or archived it goes to the project's top.
pub fn restore_task(c: &Connection, task: &str) -> Result<()> {
    let ok: Option<bool> = c
        .query_row(
            "SELECT f.archived_at IS NULL FROM window_task_folders t JOIN window_folders f ON f.id = t.folder_id WHERE t.task_id = ?1",
            [task],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?;
    if ok == Some(false) {
        unlink(c, task)?;
    }
    Ok(())
}

pub fn set_archived(c: &Connection, id: &str, archived: bool) -> Result<()> {
    let f = folder(c, id)?;
    if f.kind == PROJECT {
        return Err(UserError("project_in_settings".into()));
    }
    let parent_ok = match &f.parent_id {
        Some(p) => folder(c, p).map(|x| !x.archived).unwrap_or(false),
        None => true,
    };
    let parent = if archived || parent_ok {
        f.parent_id.clone()
    } else {
        project_top(c, &f)?
    };
    c.execute(
        "UPDATE window_folders SET archived_at = CASE WHEN ?2 THEN CAST(unixepoch('subsec') * 1000 AS INTEGER) END,
           parent_id = ?3, updated_at = CAST(unixepoch('subsec') * 1000 AS INTEGER) WHERE id = ?1",
        params![id, archived, parent],
    )
    .map_err(conflict)?;
    Ok(())
}

fn project_top(c: &Connection, f: &Folder) -> Result<Option<String>> {
    let Some(p) = &f.project else { return Ok(None) };
    c.query_row(
        "SELECT id FROM window_folders WHERE workspace = ?1 AND kind = 'project' AND project = ?2 AND archived_at IS NULL",
        params![f.workspace, p],
        |r| r.get(0),
    )
    .optional()
    .map_err(db)
}

/// Puts an icon in a cell. Whatever stood there loses its cell and is placed in the first empty one.
pub fn set_cell(
    c: &Connection,
    ws: &str,
    container: &str,
    entry: &str,
    x: i64,
    y: i64,
) -> Result<()> {
    if x < 0 || y < 0 {
        return Err(UserError("cell".into()));
    }
    c.execute(
        "DELETE FROM window_icon_cells WHERE workspace = ?1 AND container = ?2 AND cell_x = ?3 AND cell_y = ?4 AND entry != ?5",
        params![ws, container, x, y, entry],
    )
    .map_err(db)?;
    c.execute(
        "INSERT INTO window_icon_cells (workspace, container, entry, cell_x, cell_y) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (workspace, container, entry) DO UPDATE SET cell_x = excluded.cell_x, cell_y = excluded.cell_y",
        params![ws, container, entry, x, y],
    )
    .map_err(db)?;
    Ok(())
}

pub fn create_kind(c: &Connection, ws: &str, name: &str, emoji: &str) -> Result<String> {
    if emoji.trim().is_empty() {
        return Err(UserError("emoji".into()));
    }
    let id = new_id(c)?;
    c.execute(
        "INSERT INTO window_folder_kinds (id, workspace, name, emoji, sort) VALUES (?1, ?2, ?3, ?4, 100)",
        params![id, ws, clean_name(name)?, emoji.trim()],
    )
    .map_err(db)?;
    Ok(id)
}

pub fn linked_tasks(c: &Connection) -> Result<Vec<(String, String)>> {
    let mut st = c
        .prepare("SELECT t.task_id, f.workspace FROM window_task_folders t JOIN window_folders f ON f.id = t.folder_id")
        .map_err(db)?;
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db)?
        .collect::<std::result::Result<_, _>>()
        .map_err(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        c.execute_batch(include_str!("../migrations/0001_folders.sql"))
            .unwrap();
        c
    }

    fn projects() -> Vec<(String, String)> {
        vec![
            ("acme/web".into(), "web".into()),
            ("acme/api".into(), "api".into()),
        ]
    }

    fn project_folder(c: &Connection, p: &str) -> String {
        c.query_row(
            "SELECT id FROM window_folders WHERE kind = 'project' AND project = ?1",
            [p],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn ids_are_uuid_v7() {
        let c = db();
        let id = new_id(&c).unwrap();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "7");
        assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
    }

    #[test]
    fn projects_follow_settings() {
        let mut c = db();
        sync_projects(&mut c, "acme", &projects()).unwrap();
        sync_projects(&mut c, "acme", &projects()).unwrap();
        let t = tree(&c, "acme").unwrap();
        assert_eq!(t["folders"].as_array().unwrap().len(), 2);
        assert_eq!(t["kinds"].as_array().unwrap().len(), 6);
        sync_projects(&mut c, "acme", &projects()[..1]).unwrap();
        let api = folder(&c, &project_folder(&c, "acme/api")).unwrap();
        assert!(api.archived);
        let web = project_folder(&c, "acme/web");
        assert!(
            create_folder(&c, "acme", Some(&web), PROJECT, "x", None).is_err(),
            "project kind only from Settings"
        );
        assert!(
            update_folder(
                &c,
                &web,
                &FolderPatch {
                    name: Some("y"),
                    emoji: None,
                    kind: None
                }
            )
            .is_err()
        );
        assert!(move_folder(&mut c, &web, None).is_err());
    }

    #[test]
    fn moving_carries_the_project_and_refuses_cycles() {
        let mut c = db();
        sync_projects(&mut c, "acme", &projects()).unwrap();
        let web = project_folder(&c, "acme/web");
        let api = project_folder(&c, "acme/api");
        let epic = create_folder(&c, "acme", Some(&web), "epic", "Login", None).unwrap();
        let story = create_folder(&c, "acme", Some(&epic), "story", "Sign in", Some("🐞")).unwrap();
        assert_eq!(
            folder(&c, &story).unwrap().project.as_deref(),
            Some("acme/web")
        );
        assert_eq!(
            place_task(&c, "t1", Some(&story)).unwrap().as_deref(),
            Some("acme/web")
        );
        assert!(
            create_folder(&c, "acme", Some(&web), "epic", "Login", None).is_err(),
            "same name in the same place"
        );

        assert!(
            move_folder(&mut c, &epic, Some(&story)).is_err(),
            "not into its own subfolder"
        );
        assert!(move_folder(&mut c, &epic, Some(&epic)).is_err());
        let moved = move_folder(&mut c, &epic, Some(&api)).unwrap();
        assert_eq!(moved.project.as_deref(), Some("acme/api"));
        assert_eq!(moved.tasks, vec!["t1".to_string()]);
        assert_eq!(
            folder(&c, &story).unwrap().project.as_deref(),
            Some("acme/api")
        );
        let same = move_folder(&mut c, &epic, Some(&api)).unwrap();
        assert!(same.tasks.is_empty(), "same project, nothing to retag");
    }

    #[test]
    fn archive_and_restore() {
        let mut c = db();
        sync_projects(&mut c, "acme", &projects()).unwrap();
        let web = project_folder(&c, "acme/web");
        let epic = create_folder(&c, "acme", Some(&web), "epic", "E", None).unwrap();
        let story = create_folder(&c, "acme", Some(&epic), "story", "S", None).unwrap();
        place_task(&c, "t1", Some(&story)).unwrap();
        set_archived(&c, &epic, true).unwrap();
        set_archived(&c, &story, true).unwrap();
        restore_task(&c, "t1").unwrap();
        assert!(
            linked_tasks(&c).unwrap().iter().all(|(t, _)| t != "t1"),
            "archived folder: back to the project top"
        );
        set_archived(&c, &story, false).unwrap();
        assert_eq!(
            folder(&c, &story).unwrap().parent_id.as_deref(),
            Some(web.as_str()),
            "archived parent: project top"
        );
        assert!(set_archived(&c, &web, true).is_err());
    }

    #[test]
    fn cells_swap_out_the_previous_icon() {
        let c = db();
        set_cell(&c, "acme", DESKTOP, "task:a", 0, 0).unwrap();
        set_cell(&c, "acme", DESKTOP, "task:b", 0, 0).unwrap();
        let t = tree(&c, "acme").unwrap();
        let cells = t["cells"].as_array().unwrap();
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0]["entry"], "task:b");
        assert!(set_cell(&c, "acme", DESKTOP, "task:b", -1, 0).is_err());
    }

    #[test]
    fn custom_kinds_keep_their_name() {
        let c = db();
        let k = create_kind(&c, "acme", "Auth bugs", "🐞").unwrap();
        let f = create_folder(&c, "acme", None, &k, "Tokens", None).unwrap();
        assert_eq!(folder(&c, &f).unwrap().kind, k);
        assert!(
            create_folder(&c, "other", None, &k, "x", None).is_err(),
            "kinds belong to one workspace"
        );
        assert!(create_kind(&c, "acme", " ", "🐞").is_err());
    }
}
