//! Scans a scope for added, changed and removed files and indexes only those. A file is read again only when
//! its size or time changed and then only re-indexed when its SHA-256 changed.
use crate::docs::extract;
use crate::docs::model::{Doc, Scope};
use crate::docs::store::Store;
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_FILES: usize = 20_000;
const MAX_DEPTH: usize = 12;

pub struct Change {
    pub path: PathBuf,
    pub rel: String,
    pub size: i64,
    pub mtime: i64,
    pub hash: String,
    /// The file is new or its hash changed (not only its time).
    pub changed: bool,
    pub doc: Option<i64>,
}

#[derive(Default)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub removed: Vec<i64>,
}

impl Plan {
    /// Files that will be indexed or dropped: what the screen shows as changed files.
    pub fn count(&self) -> i64 {
        (self.changes.iter().filter(|c| c.changed).count() + self.removed.len()) as i64
    }
}

/// A folder inside a vault given as `a/b`. Empty means the whole vault. `..`, absolute paths and drive letters fail.
pub fn safe_folder(folder: &str) -> Option<PathBuf> {
    let f = folder.trim().trim_matches('/').replace('\\', "/");
    let p = PathBuf::from(&f);
    if p.components().all(|c| matches!(c, Component::Normal(_))) || f.is_empty() {
        Some(p)
    } else {
        None
    }
}

fn hidden(name: &str) -> bool {
    name.starts_with('.') || name == "node_modules" || name == "__pycache__"
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        if hidden(&name) {
            continue;
        }
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            walk(&e.path(), depth + 1, out);
        } else if kind.is_file() && extract::supported(&e.path()) {
            out.push(e.path());
            if out.len() >= MAX_FILES {
                return;
            }
        }
    }
}

/// Folders of a vault for the folder picker: `a`, `a/b`, up to three levels, hidden folders skipped.
pub fn folders(root: &Path) -> Vec<(String, usize)> {
    let mut out = vec![];
    fn go(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, usize)>) {
        if depth > 3 || out.len() >= 500 {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut dirs: Vec<_> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .collect();
        dirs.sort_by_key(|e| e.file_name());
        for e in dirs {
            let name = e.file_name().to_string_lossy().to_string();
            if hidden(&name) {
                continue;
            }
            let rel = e
                .path()
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or(name);
            let mut files = vec![];
            walk(&e.path(), 0, &mut files);
            out.push((rel, files.len()));
            go(root, &e.path(), depth + 1, out);
        }
    }
    go(root, root, 1, &mut out);
    out
}

/// The files of a scope with the name shown in results (`<vault>/<folder>/<file>`, or the file name).
pub fn files(
    scope: &Scope,
    vaults: &HashMap<String, PathBuf>,
) -> Result<Vec<(PathBuf, String)>, String> {
    match scope.kind.as_str() {
        "vault" => {
            let vault = scope.vault.clone().unwrap_or_default();
            let root = vaults.get(&vault).ok_or("error.no_vault")?;
            let folder = safe_folder(scope.folder.as_deref().unwrap_or_default())
                .ok_or("error.bad_folder")?;
            let dir = root.join(&folder);
            if !dir.is_dir() {
                return Err("error.folder_missing".into());
            }
            let mut list = vec![];
            walk(&dir, 0, &mut list);
            Ok(list
                .into_iter()
                .map(|p| {
                    let rel = p
                        .strip_prefix(root)
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    (p, format!("{vault}/{rel}"))
                })
                .collect())
        }
        _ => {
            let path = PathBuf::from(scope.path.clone().unwrap_or_default());
            if !path.is_file() {
                return Err("error.file_missing".into());
            }
            Ok(vec![(path, scope.name.clone())])
        }
    }
}

fn stamp(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// What changed in a scope since its last index.
pub fn plan(
    store: &Store,
    scope: &Scope,
    vaults: &HashMap<String, PathBuf>,
) -> Result<Plan, String> {
    let list = files(scope, vaults)?;
    let mut known: HashMap<String, Doc> = store
        .docs(&scope.id)
        .into_iter()
        .map(|d| (d.path.clone(), d))
        .collect();
    let mut plan = Plan::default();
    for (path, rel) in list {
        let key = path.to_string_lossy().to_string();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let size = meta.len() as i64;
        let mtime = stamp(&meta);
        let doc = known.remove(&key);
        if let Some(d) = &doc
            && d.size == size
            && d.mtime == mtime
            && d.rel == rel
            && d.status != "error"
        {
            continue;
        }
        if meta.len() > extract::MAX_BYTES {
            plan.changes.push(Change {
                path,
                rel,
                size,
                mtime,
                hash: String::new(),
                changed: true,
                doc: doc.map(|d| d.id),
            });
            continue;
        }
        let Ok(bytes) = fs::read(&path) else { continue };
        let hash = extract::hash(&bytes);
        let changed = doc
            .as_ref()
            .is_none_or(|d| d.hash != hash || d.status == "error" || d.rel != rel);
        plan.changes.push(Change {
            path,
            rel,
            size,
            mtime,
            hash,
            changed,
            doc: doc.map(|d| d.id),
        });
    }
    plan.removed = known.into_values().map(|d| d.id).collect();
    Ok(plan)
}

/// Indexes one changed file. Returns the doc status: `ok`, `empty` or `error`.
pub fn index_file(store: &Store, scope: &Scope, c: &Change) -> String {
    if !c.changed {
        if let Some(id) = c.doc {
            store.touch_doc(id, c.mtime);
        }
        return "ok".into();
    }
    let mut doc = Doc {
        scope: scope.id.clone(),
        path: c.path.to_string_lossy().to_string(),
        rel: c.rel.clone(),
        hash: c.hash.clone(),
        size: c.size,
        mtime: c.mtime,
        ..Default::default()
    };
    // Read again here instead of keeping every changed file in memory between the scan and the index.
    let result = if c.size as u64 > extract::MAX_BYTES {
        Err("error.too_big".to_string())
    } else {
        match fs::read(&c.path) {
            Ok(bytes) => {
                doc.hash = extract::hash(&bytes);
                doc.size = bytes.len() as i64;
                extract::extract(&c.path, &bytes)
            }
            Err(_) => Err("error.read".to_string()),
        }
    };
    let paras = match result {
        Ok(p) if p.is_empty() => {
            doc.status = "empty".into();
            vec![]
        }
        Ok(p) => {
            doc.status = "ok".into();
            p
        }
        Err(e) => {
            doc.status = "error".into();
            doc.error = Some(e);
            vec![]
        }
    };
    if let Err(e) = store.put_doc(&doc, &paras) {
        eprintln!("index {}: {e}", c.rel);
        return "error".into();
    }
    doc.status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_stay_inside_the_vault() {
        assert_eq!(safe_folder("CS/정책/"), Some(PathBuf::from("CS/정책")));
        assert_eq!(safe_folder(""), Some(PathBuf::from("")));
        assert_eq!(safe_folder("../x"), None);
        assert_eq!(safe_folder("a/../../b"), None);
        assert!(safe_folder("C:/Windows").is_none() || cfg!(not(windows)));
    }
}
