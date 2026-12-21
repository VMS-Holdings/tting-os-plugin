//! Postgres, read only: every query runs in a READ ONLY transaction with a 30-second statement timeout, over TLS when
//! the server offers it (`sslmode` in the connection string decides, default `prefer`).
use crate::data::model::{Column, TableInfo};
use crate::data::query::Param;
use crate::data::util::ident;
use postgres::{Client, Config};
use std::sync::Arc;
use std::time::Duration;

pub const TIMEOUT: Duration = Duration::from_secs(30);

fn tls() -> tokio_postgres_rustls::MakeRustlsConnect {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // ring builds on every target without extra tools (aws-lc-rs needs cmake); post-quantum key exchange is not needed here.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports the default protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    tokio_postgres_rustls::MakeRustlsConnect::new(config)
}

fn connect(url: &str) -> Result<Client, String> {
    let mut config: Config = url.trim().parse().map_err(|_| "error.pg_url".to_string())?;
    config.connect_timeout(TIMEOUT);
    config.application_name("tting-task-manager customer_service");
    config.connect(tls()).map_err(|e| {
        eprintln!("postgres connect: {e}");
        let s = e.to_string();
        if s.contains("password") || s.contains("authentication") {
            "error.pg_auth".to_string()
        } else {
            "error.pg_connect".to_string()
        }
    })
}

/// Host, port and user without the password, for the source list.
pub fn describe(url: &str) -> String {
    let Ok(config) = url.trim().parse::<Config>() else {
        return String::new();
    };
    let host = config
        .get_hosts()
        .first()
        .map(|h| match h {
            postgres::config::Host::Tcp(s) => s.clone(),
            #[allow(unreachable_patterns)]
            _ => "local".into(),
        })
        .unwrap_or_default();
    let port = config.get_ports().first().copied().unwrap_or(5432);
    let user = config.get_user().unwrap_or_default();
    let db = config.get_dbname().unwrap_or_default();
    format!("postgres://{user}@{host}:{port}/{db}")
}

pub enum Cell {
    Text(Option<String>),
    Num(Option<f64>),
}

/// Runs one query in a read-only transaction. `num_cols` are the column positions read as numbers, the rest as text.
pub fn query(
    url: &str,
    sql: &str,
    params: &[Param],
    num_cols: &[usize],
) -> Result<Vec<Vec<Cell>>, String> {
    let mut client = connect(url)?;
    let mut tx = client
        .build_transaction()
        .read_only(true)
        .start()
        .map_err(|e| {
            eprintln!("postgres begin: {e}");
            "error.pg_query".to_string()
        })?;
    tx.batch_execute(&format!(
        "SET LOCAL statement_timeout = {}",
        TIMEOUT.as_millis()
    ))
    .map_err(|_| "error.pg_query".to_string())?;
    let texts: Vec<String> = params.iter().map(Param::as_text).collect();
    let refs: Vec<&(dyn postgres::types::ToSql + Sync)> = texts
        .iter()
        .map(|s| s as &(dyn postgres::types::ToSql + Sync))
        .collect();
    let rows = tx.query(sql, &refs).map_err(|e| {
        eprintln!("postgres query: {e}\n{sql}");
        if e.to_string().contains("statement timeout") {
            "error.pg_timeout".to_string()
        } else {
            "error.pg_query".to_string()
        }
    })?;
    let _ = tx.rollback();
    rows.iter()
        .map(|r| {
            (0..r.len())
                .map(|i| {
                    if num_cols.contains(&i) {
                        number(r, i).map(Cell::Num)
                    } else {
                        r.try_get(i).map(Cell::Text)
                    }
                })
                .collect::<Result<_, _>>()
        })
        .collect::<Result<_, _>>()
        .map_err(|e| {
            eprintln!("postgres read: {e}\n{sql}");
            "error.pg_query".to_string()
        })
}

fn number(r: &postgres::Row, i: usize) -> Result<Option<f64>, postgres::Error> {
    use postgres::types::Type;
    Ok(match *r.columns()[i].type_() {
        Type::INT8 => r.try_get::<_, Option<i64>>(i)?.map(|n| n as f64),
        Type::INT4 => r.try_get::<_, Option<i32>>(i)?.map(f64::from),
        _ => r.try_get(i)?,
    })
}

fn kind(data_type: &str) -> &'static str {
    let t = data_type.to_ascii_lowercase();
    if [
        "integer",
        "bigint",
        "smallint",
        "numeric",
        "real",
        "double precision",
        "decimal",
        "money",
    ]
    .iter()
    .any(|k| t.starts_with(k))
    {
        "number"
    } else if t.starts_with("timestamp") || t == "date" {
        "date"
    } else {
        "text"
    }
}

/// Tables and views of one schema (all user schemas when `schema` is empty), with columns and estimated rows.
pub fn tables(url: &str, schema: Option<&str>) -> Result<Vec<TableInfo>, String> {
    let schema = schema.unwrap_or_default().to_string();
    let rows = query(
        url,
        "SELECT c.table_schema::text, c.table_name::text, c.column_name::text, c.data_type::text,
                coalesce((SELECT s.n_live_tup FROM pg_stat_user_tables s WHERE s.schemaname = c.table_schema AND s.relname = c.table_name), 0)::float8
           FROM information_schema.columns c
          WHERE c.table_schema NOT IN ('pg_catalog', 'information_schema') AND c.table_schema NOT LIKE 'pg_%'
            AND ($1::text = '' OR c.table_schema = $1::text)
          ORDER BY 1, 2, c.ordinal_position
          LIMIT 20000",
        &[Param::Text(schema)],
        &[4],
    )?;
    let mut out: Vec<TableInfo> = Vec::new();
    for r in rows {
        let text = |i: usize| match &r[i] {
            Cell::Text(t) => t.clone().unwrap_or_default(),
            Cell::Num(_) => String::new(),
        };
        let (s, t, c, ty) = (text(0), text(1), text(2), text(3));
        let est = match r[4] {
            Cell::Num(n) => n.unwrap_or(0.0) as i64,
            _ => 0,
        };
        let name = format!("{s}.{t}");
        if out.last().map(|x| x.name != name).unwrap_or(true) {
            if out.len() >= 300 {
                break;
            }
            out.push(TableInfo {
                name: name.clone(),
                sql: format!("{}.{}", ident(&s), ident(&t)),
                columns: vec![],
                rows: est,
            });
        }
        if let Some(last) = out.last_mut() {
            last.columns.push(Column {
                name: c,
                kind: kind(&ty).into(),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_the_password_and_maps_types() {
        assert_eq!(
            describe("postgres://readonly:pw@db.shop.local:5432/shop"),
            "postgres://readonly@db.shop.local:5432/shop"
        );
        assert_eq!(
            describe("host=db user=ro dbname=x password=p"),
            "postgres://ro@db:5432/x"
        );
        assert_eq!(kind("timestamp with time zone"), "date");
        assert_eq!(kind("numeric(10,2)"), "number");
        assert_eq!(kind("character varying"), "text");
        assert!(matches!(connect("not a url at all ::"), Err(e) if e == "error.pg_url"));
    }

    /// Needs a real server: `CUSTOMER_SERVICE_TEST_PG=postgres://… cargo test reads_counts`.
    #[test]
    fn reads_counts_and_reports_unreadable_columns() {
        let Ok(url) = std::env::var("CUSTOMER_SERVICE_TEST_PG") else {
            return;
        };
        let rows = query(
            &url,
            "SELECT count(*), 7::int4, 1.5::float8, 'a' FROM generate_series(1, 3)",
            &[],
            &[0, 1, 2],
        )
        .unwrap();
        assert!(matches!(
            rows[0].as_slice(),
            [Cell::Num(Some(3.0)), Cell::Num(Some(7.0)), Cell::Num(Some(1.5)), Cell::Text(Some(a))] if a == "a"
        ));
        assert_eq!(
            query(&url, "SELECT count(*)", &[], &[]).err().as_deref(),
            Some("error.pg_query")
        );
    }
}
