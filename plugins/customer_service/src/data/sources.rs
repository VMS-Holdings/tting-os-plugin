//! Bringing source data in: CSV files and addresses, workbooks and typed-in tables go into the plugin's SQLite file;
//! Postgres only has its table list read.
use crate::data::ingest::{self, Raw};
use crate::data::model::{Column, Source, TableInfo};
use crate::data::pg;
use crate::data::store::Store;
use std::fs;
use std::path::{Path, PathBuf};

pub fn table_name(source: &str, n: usize) -> String {
    format!("d_{source}_{n}")
}

fn import(
    store: &Store,
    source: &str,
    n: usize,
    name: &str,
    raw: &Raw,
    keep: &[TableInfo],
) -> Result<TableInfo, String> {
    let mut columns = ingest::infer_kinds(raw);
    // A column whose kind the user set by hand (typed-in tables) keeps it if every value still fits.
    if let Some(old) = keep.iter().find(|t| t.name == name) {
        for c in columns.iter_mut() {
            if let Some(o) = old.columns.iter().find(|o| o.name == c.name)
                && o.kind == "text"
            {
                c.kind = "text".into();
            }
        }
    }
    let rows = ingest::typed_rows(raw, &columns);
    let sql = table_name(source, n);
    store.replace_table(&sql, &columns, &rows)?;
    Ok(TableInfo {
        name: name.to_string(),
        sql,
        columns,
        rows: rows.len() as i64,
    })
}

/// Only files inside the plugin's data folder (drops, its own copies) may be read.
pub fn inside(root: &Path, path: &str) -> Result<PathBuf, String> {
    let p = fs::canonicalize(path).map_err(|_| "error.no_file".to_string())?;
    let r = fs::canonicalize(root).map_err(|_| "error.no_file".to_string())?;
    if !p.starts_with(&r) || !p.is_file() {
        return Err("error.no_file".into());
    }
    Ok(p)
}

/// Reads the source again and replaces its tables. Updates `tables`, `file_size`; the caller sets status.
pub fn sync(store: &Store, s: &mut Source, pg_url: Option<&str>) -> Result<(), String> {
    let old = s.tables.clone();
    let tables = match s.kind.as_str() {
        "csv_file" => {
            let path = inside(&store.root, s.path.as_deref().unwrap_or_default())?;
            let meta = fs::metadata(&path).map_err(|_| "error.no_file".to_string())?;
            if meta.len() > ingest::MAX_BYTES {
                return Err("error.too_large".into());
            }
            s.file_size = Some(meta.len());
            let text = ingest::decode(&fs::read(&path).map_err(|_| "error.no_file".to_string())?);
            let raw = ingest::parse_csv(&text, s.header)?;
            vec![import(store, &s.id, 1, &s.name, &raw, &old)?]
        }
        "csv_url" => {
            let text = ingest::fetch(s.url.as_deref().unwrap_or_default())?;
            s.file_size = Some(text.len() as u64);
            let raw = ingest::parse_csv(&text, s.header)?;
            vec![import(store, &s.id, 1, &s.name, &raw, &old)?]
        }
        "xlsx" => {
            let path = inside(&store.root, s.path.as_deref().unwrap_or_default())?;
            s.file_size = fs::metadata(&path).ok().map(|m| m.len());
            let sheets = ingest::read_workbook(&path, &s.sheets, s.header)?;
            let mut out = Vec::new();
            for (i, (name, raw)) in sheets.iter().enumerate() {
                out.push(import(store, &s.id, i + 1, name, raw, &old)?);
            }
            out
        }
        "manual" => old.clone(),
        // Conversations of the CX section: the table is a view over them, only its size is read again.
        "cx" => vec![crate::cx::template::table(store)?],
        "postgres" => {
            let url = pg_url
                .filter(|u| !u.trim().is_empty())
                .ok_or("error.no_pg_url")?;
            s.url = Some(pg::describe(url));
            pg::tables(url, s.schema.as_deref())?
        }
        _ => return Err("error.bad_kind".into()),
    };
    for t in &old {
        if s.kind != "postgres" && s.kind != "cx" && !tables.iter().any(|n| n.sql == t.sql) {
            store.drop_table(&t.sql);
        }
    }
    s.tables = tables;
    Ok(())
}

/// Saves a typed-in table: column names and kinds as given, rows as text cells.
pub fn save_manual(
    store: &Store,
    s: &mut Source,
    columns: Vec<Column>,
    rows: Vec<Vec<String>>,
) -> Result<(), String> {
    if columns.is_empty() {
        return Err("error.need_columns".into());
    }
    if columns.len() > ingest::MAX_COLUMNS || rows.len() > 5000 {
        return Err("error.too_large".into());
    }
    let names = ingest::clean_names(columns.iter().map(|c| c.name.clone()).collect());
    let columns: Vec<Column> = names
        .into_iter()
        .zip(&columns)
        .map(|(name, c)| Column {
            name,
            kind: if crate::data::model::COLUMN_KINDS.contains(&c.kind.as_str()) {
                c.kind.clone()
            } else {
                "text".into()
            },
        })
        .collect();
    let width = columns.len();
    let rows: Vec<Vec<String>> = rows
        .into_iter()
        .map(|mut r| {
            r.resize(width, String::new());
            r
        })
        .filter(|r| r.iter().any(|v| !v.trim().is_empty()))
        .collect();
    let typed: Vec<Vec<rusqlite::types::Value>> = rows
        .iter()
        .map(|r| {
            columns
                .iter()
                .enumerate()
                .map(|(i, c)| ingest::typed(&r[i], &c.kind))
                .collect()
        })
        .collect();
    let sql = table_name(&s.id, 1);
    store.replace_table(&sql, &columns, &typed)?;
    s.tables = vec![TableInfo {
        name: s.name.clone(),
        sql,
        columns,
        rows: typed.len() as i64,
    }];
    Ok(())
}

/// Text sent inline for a CSV file source is kept as `<data>/files/<id>.csv`, so it can be read again.
pub fn keep_text(store: &Store, id: &str, text: &str) -> Result<String, String> {
    let path = store.root.join("files").join(format!("{id}.csv"));
    crate::util::write_atomic(&path, text.as_bytes())?;
    Ok(path.to_string_lossy().to_string())
}

pub fn forget(store: &Store, s: &Source) {
    if s.kind != "postgres" && s.kind != "cx" {
        for t in &s.tables {
            store.drop_table(&t.sql);
        }
    }
    let own = store.root.join("files").join(format!("{}.csv", s.id));
    let _ = fs::remove_file(own);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_csv_files_and_refuses_paths_outside_data() {
        let dir = std::env::temp_dir().join(format!("data-link-src-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("drops/a")).unwrap();
        fs::write(
            dir.join("drops/a/orders.csv"),
            "id,at,amount\nA1,2026-12-01,100\nA2,2026-12-02,250\n",
        )
        .unwrap();
        let store = Store::new(&dir, &dir.join("t.sqlite"));
        let mut s = Source {
            id: "00000000000000aa".into(),
            name: "orders".into(),
            kind: "csv_file".into(),
            path: Some(dir.join("drops/a/orders.csv").to_string_lossy().to_string()),
            header: true,
            status: "ok".into(),
            ..Default::default()
        };
        sync(&store, &mut s, None).unwrap();
        assert_eq!(s.tables.len(), 1);
        assert_eq!(s.tables[0].rows, 2);
        assert_eq!(
            s.tables[0].columns[2],
            Column {
                name: "amount".into(),
                kind: "number".into()
            }
        );
        let sum: f64 = store
            .conn()
            .unwrap()
            .query_row("SELECT sum(amount) FROM d_00000000000000aa_1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(sum, 350.0);
        let outside =
            std::env::temp_dir().join(format!("data-link-out-{}.csv", std::process::id()));
        fs::write(&outside, "a\n1\n").unwrap();
        s.path = Some(outside.to_string_lossy().to_string());
        assert_eq!(
            sync(&store, &mut s, None).err().as_deref(),
            Some("error.no_file")
        );
        let _ = fs::remove_file(outside);
        fs::remove_dir_all(dir).unwrap();
    }
}
