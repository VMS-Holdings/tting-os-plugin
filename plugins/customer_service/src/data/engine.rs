//! Reading data: previews, records and metric queries. Shared by the app process and the MCP server.
use crate::data::model::{Filter, Metric, Object, Source, TableInfo};
use crate::data::pg;
use crate::data::query::{self, AggSpec, Dialect, Param, RecordSpec, Target};
use crate::data::store::{Store, err};
use crate::data::util::next_day;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime};
use rusqlite::types::Value as Sql;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};

pub struct Engine {
    pub store: Store,
    pub pg_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub t: Option<String>,
    pub by: Option<String>,
    pub v: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Series {
    pub points: Vec<Point>,
    pub total: Option<f64>,
}

/// One metric query: range, grain, optional split and extra filters.
#[derive(Clone, Debug)]
pub struct Ask {
    pub from: String,
    pub to: String,
    pub grain: String,
    pub by: Option<String>,
    pub filters: Vec<Filter>,
}

fn sql_param(p: &Param) -> Sql {
    match p {
        Param::Text(s) => Sql::Text(s.clone()),
        Param::Num(n) => Sql::Real(*n),
    }
}

fn sql_json(v: Sql) -> Value {
    match v {
        Sql::Null => Value::Null,
        Sql::Integer(i) => json!(i),
        Sql::Real(f) => {
            if f.fract() == 0.0 && f.abs() < 9e15 {
                json!(f as i64)
            } else {
                json!(f)
            }
        }
        Sql::Text(s) => Value::String(s),
        Sql::Blob(_) => Value::Null,
    }
}

/// Default range for a grain ending today: 48 hours, 30 days, 12 weeks, 12 months.
pub fn default_range(grain: &str, today: NaiveDate) -> (String, String) {
    let from = match grain {
        "hour" => today - Duration::days(1),
        "week" => {
            today
                - Duration::weeks(11)
                - Duration::days(today.weekday().num_days_from_monday() as i64)
        }
        "month" => {
            NaiveDate::from_ymd_opt(today.year() - 1, today.month(), 1).unwrap_or(today)
                + chrono::Months::new(1)
        }
        _ => today - Duration::days(29),
    };
    (
        from.format("%Y-%m-%d").to_string(),
        today.format("%Y-%m-%d").to_string(),
    )
}

/// Every bucket key from `from` to `to` (inclusive dates), in the format the queries return.
pub fn buckets(grain: &str, from: &str, to: &str) -> Vec<String> {
    let (Ok(f), Ok(t)) = (
        NaiveDate::parse_from_str(from, "%Y-%m-%d"),
        NaiveDate::parse_from_str(to, "%Y-%m-%d"),
    ) else {
        return vec![];
    };
    let mut out = Vec::new();
    match grain {
        "hour" => {
            let mut x: NaiveDateTime = f.and_hms_opt(0, 0, 0).unwrap_or_default();
            let end = t.and_hms_opt(23, 0, 0).unwrap_or_default();
            while x <= end && out.len() < 24 * 93 {
                out.push(x.format("%Y-%m-%dT%H:00").to_string());
                x += Duration::hours(1);
            }
        }
        "day" => {
            let mut x = f;
            while x <= t && out.len() < 3700 {
                out.push(x.format("%Y-%m-%d").to_string());
                x += Duration::days(1);
            }
        }
        "week" => {
            let mut x = f - Duration::days(f.weekday().num_days_from_monday() as i64);
            while x <= t && out.len() < 600 {
                out.push(x.format("%Y-%m-%d").to_string());
                x += Duration::weeks(1);
            }
        }
        "month" => {
            let mut x = NaiveDate::from_ymd_opt(f.year(), f.month(), 1).unwrap_or(f);
            while x <= t && out.len() < 600 {
                out.push(x.format("%Y-%m-%d").to_string());
                x = x + chrono::Months::new(1);
            }
        }
        _ => {}
    }
    out
}

/// Combines two series point by point. Missing points of `a` count as 0; a ratio with no or zero `b` is left out.
pub fn combine(op: &str, scale: f64, a: &Series, b: &Series) -> Series {
    let f = |x: Option<f64>, y: Option<f64>| -> Option<f64> {
        match op {
            "ratio" => match y {
                Some(y) if y != 0.0 => Some(x.unwrap_or(0.0) / y * scale),
                _ => None,
            },
            "diff" => Some((x.unwrap_or(0.0) - y.unwrap_or(0.0)) * scale),
            _ => Some((x.unwrap_or(0.0) + y.unwrap_or(0.0)) * scale),
        }
    };
    let key = |p: &Point| (p.t.clone(), p.by.clone());
    let am: HashMap<_, f64> = a.points.iter().map(|p| (key(p), p.v)).collect();
    let bm: HashMap<_, f64> = b.points.iter().map(|p| (key(p), p.v)).collect();
    let mut keys: Vec<(Option<String>, Option<String>)> =
        a.points.iter().chain(&b.points).map(key).collect();
    keys.sort();
    keys.dedup();
    let points = keys
        .into_iter()
        .filter_map(|k| {
            f(am.get(&k).copied(), bm.get(&k).copied()).map(|v| Point { t: k.0, by: k.1, v })
        })
        .collect();
    Series {
        points,
        total: f(a.total, b.total),
    }
}

impl Engine {
    pub fn new(store: Store, pg_url: Option<String>) -> Self {
        Engine { store, pg_url }
    }

    fn pg(&self) -> Result<&str, String> {
        self.pg_url
            .as_deref()
            .filter(|u| !u.trim().is_empty())
            .ok_or_else(|| err("error.no_pg_url"))
    }

    pub fn table_of<'a>(&self, source: &'a Source, table: &str) -> Result<&'a TableInfo, String> {
        source.table(table).ok_or_else(|| err("error.no_table"))
    }

    pub fn target(&self, object: &Object) -> Result<(Target, Source), String> {
        let source = self
            .store
            .source(&object.source)
            .ok_or_else(|| err("error.no_source"))?;
        let table = self.table_of(&source, &object.table)?;
        let mut fields = BTreeMap::new();
        for c in &table.columns {
            let kind = object
                .property(&c.name)
                .map(|p| p.kind.clone())
                .unwrap_or_else(|| c.kind.clone());
            fields.insert(c.name.clone(), kind);
        }
        let ai = self
            .store
            .ai_properties()
            .into_iter()
            .filter(|p| p.object == object.id)
            .map(|p| (p.id.clone(), p.value_kind().to_string()))
            .collect();
        let dialect = if source.kind == "postgres" {
            Dialect::Postgres
        } else {
            Dialect::Sqlite
        };
        let t = Target {
            dialect,
            table: if dialect == Dialect::Sqlite {
                crate::data::util::ident(&table.sql)
            } else {
                table.sql.clone()
            },
            key: object.key.clone(),
            fields,
            ai,
        };
        Ok((t, source.clone()))
    }

    /// Rows as JSON values. `nums` are the positions read as numbers on Postgres.
    pub fn run(
        &self,
        t: &Target,
        sql: &str,
        params: &[Param],
        nums: &[usize],
    ) -> Result<Vec<Vec<Value>>, String> {
        match t.dialect {
            Dialect::Sqlite => {
                let conn = self.store.conn()?;
                let mut stmt = conn.prepare(sql).map_err(|e| {
                    eprintln!("sqlite: {e}\n{sql}");
                    err("error.query")
                })?;
                let n = stmt.column_count();
                let rows = stmt
                    .query_map(
                        rusqlite::params_from_iter(params.iter().map(sql_param)),
                        |r| {
                            (0..n)
                                .map(|i| r.get::<_, Sql>(i).map(sql_json))
                                .collect::<rusqlite::Result<Vec<Value>>>()
                        },
                    )
                    .map_err(|e| {
                        eprintln!("sqlite: {e}\n{sql}");
                        err("error.query")
                    })?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| {
                    eprintln!("sqlite: {e}");
                    err("error.query")
                })
            }
            Dialect::Postgres => {
                let rows = pg::query(self.pg()?, sql, params, nums)?;
                Ok(rows
                    .into_iter()
                    .map(|r| {
                        r.into_iter()
                            .map(|c| match c {
                                pg::Cell::Text(s) => s.map(Value::String).unwrap_or(Value::Null),
                                pg::Cell::Num(n) => n.map(|f| json!(f)).unwrap_or(Value::Null),
                            })
                            .collect()
                    })
                    .collect())
            }
        }
    }

    fn aggregate_points(&self, t: &Target, spec: &AggSpec) -> Result<Vec<Point>, String> {
        let built = query::aggregate(t, spec)?;
        let width = built.has_t as usize + built.has_by as usize;
        let rows = self.run(t, &built.sql, &built.params, &[width])?;
        let text = |v: &Value| match v {
            Value::String(s) => Some(s.clone()),
            Value::Null => None,
            o => Some(o.to_string()),
        };
        let split = |r: &Vec<Value>| -> (Option<String>, Option<String>) {
            let tt = if built.has_t {
                r.first().and_then(text)
            } else {
                None
            };
            let by = if built.has_by {
                r.get(built.has_t as usize).and_then(text)
            } else {
                None
            };
            (tt, by)
        };
        if built.raw_values {
            let p = spec.percentile.unwrap_or(50) as f64 / 100.0;
            let mut groups: BTreeMap<(Option<String>, Option<String>), Vec<f64>> = BTreeMap::new();
            for r in &rows {
                if let Some(v) = r.get(width).and_then(Value::as_f64) {
                    groups.entry(split(r)).or_default().push(v);
                }
            }
            return Ok(groups
                .into_iter()
                .filter_map(|(k, mut vals)| {
                    vals.sort_by(|a, b| a.total_cmp(b));
                    query::percentile(&vals, p).map(|v| Point { t: k.0, by: k.1, v })
                })
                .collect());
        }
        Ok(rows
            .iter()
            .filter_map(|r| {
                let v = r.get(width).and_then(Value::as_f64)?;
                let (tt, by) = split(r);
                Some(Point { t: tt, by, v })
            })
            .collect())
    }

    /// A metric (saved or not yet saved) over a range. `depth` stops derived metrics that point at each other.
    pub fn eval(&self, m: &Metric, ask: &Ask, depth: u8) -> Result<Series, String> {
        if depth > 4 {
            return Err(err("error.metric_loop"));
        }
        if m.calc == "derived" {
            let d = m.derived.as_ref().ok_or_else(|| err("error.bad_derived"))?;
            let get = |id: &str| self.store.metric(id).ok_or_else(|| err("error.no_metric"));
            let a = self.eval(&get(&d.a)?, ask, depth + 1)?;
            let b = self.eval(&get(&d.b)?, ask, depth + 1)?;
            return Ok(combine(&d.op, d.scale, &a, &b));
        }
        let object = self
            .store
            .object(&m.object)
            .ok_or_else(|| err("error.no_object"))?;
        let (t, _) = self.target(&object)?;
        let time = m.time.clone().or(object.time.clone());
        let mut filters = m.filters.clone();
        filters.extend(ask.filters.iter().cloned());
        let to_excl = next_day(&ask.to).ok_or_else(|| err("error.bad_range"))?;
        let spec = |grain: Option<&'static str>| AggSpec {
            agg: &m.agg,
            percentile: m.percentile,
            field: m.field.as_deref(),
            sla: m.sla.as_ref(),
            filters: &filters,
            time: time.as_deref(),
            from: Some(&ask.from),
            to_excl: Some(&to_excl),
            grain,
            by: ask.by.as_deref(),
        };
        let grain: &'static str = crate::data::model::GRAINS
            .iter()
            .find(|g| **g == ask.grain)
            .copied()
            .ok_or_else(|| err("error.bad_grain"))?;
        let mut points = self.aggregate_points(&t, &spec(Some(grain)))?;
        let mut total_spec = spec(None);
        total_spec.by = None;
        let total = self.aggregate_points(&t, &total_spec)?.first().map(|p| p.v);
        let zero_fill = matches!(m.agg.as_str(), "count" | "sum" | "count_distinct");
        if zero_fill && ask.by.is_none() {
            let have: HashMap<String, f64> = points
                .iter()
                .filter_map(|p| Some((p.t.clone()?, p.v)))
                .collect();
            points = buckets(grain, &ask.from, &ask.to)
                .into_iter()
                .map(|k| Point {
                    v: have.get(&k).copied().unwrap_or(0.0),
                    t: Some(k),
                    by: None,
                })
                .collect();
        }
        let total = total.or(if zero_fill { Some(0.0) } else { None });
        Ok(Series { points, total })
    }

    pub fn ask_from(&self, m: &Metric, args: &Value) -> Result<Ask, String> {
        let grain = args["grain"]
            .as_str()
            .filter(|g| !g.is_empty())
            .map(String::from)
            .or_else(|| Some(m.grain.clone()).filter(|g| !g.is_empty()))
            .unwrap_or_else(|| "day".into());
        if !crate::data::model::GRAINS.contains(&grain.as_str()) {
            return Err(err("error.bad_grain"));
        }
        let (df, dt) = default_range(&grain, Local::now().date_naive());
        let date = |k: &str, d: String| -> Result<String, String> {
            match args[k].as_str().filter(|s| !s.is_empty()) {
                Some(s) => {
                    let s = s.get(..10).unwrap_or(s);
                    NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| err("error.bad_range"))?;
                    Ok(s.to_string())
                }
                None => Ok(d),
            }
        };
        let from = date("from", df)?;
        let to = date("to", dt)?;
        if from > to {
            return Err(err("error.bad_range"));
        }
        let by = match &args["by"] {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Array(a) => a.first().and_then(Value::as_str).map(String::from),
            _ => None,
        };
        let filters: Vec<Filter> =
            serde_json::from_value(args["filters"].clone()).unwrap_or_default();
        Ok(Ask {
            from,
            to,
            grain,
            by,
            filters,
        })
    }

    /// The `query` contract: `{ metric, series, total, unit, target, good_direction, grain, from, to, by }`.
    pub fn query_json(&self, m: &Metric, ask: &Ask) -> Result<Value, String> {
        let mut s = self.eval(m, ask, 0)?;
        if ask.by.is_some() {
            let mut sums: HashMap<String, f64> = HashMap::new();
            for p in &s.points {
                *sums.entry(p.by.clone().unwrap_or_default()).or_default() += p.v.abs();
            }
            if sums.len() > 50 {
                let mut order: Vec<(String, f64)> = sums.into_iter().collect();
                order.sort_by(|a, b| b.1.total_cmp(&a.1));
                let keep: std::collections::HashSet<String> =
                    order.into_iter().take(50).map(|x| x.0).collect();
                s.points
                    .retain(|p| keep.contains(p.by.as_deref().unwrap_or_default()));
            }
        }
        let series: Vec<Value> = s
            .points
            .iter()
            .map(|p| {
                let mut o = Map::new();
                o.insert("t".into(), json!(p.t));
                o.insert("value".into(), json!(round(p.v)));
                if ask.by.is_some() {
                    o.insert("by".into(), json!(p.by.clone().unwrap_or_default()));
                }
                Value::Object(o)
            })
            .collect();
        let mut out = json!({
            "metric": { "id": m.id, "name": m.name },
            "series": series,
            "total": s.total.map(round),
            "unit": m.unit,
            "good_direction": if m.good_direction.is_empty() { "up" } else { &m.good_direction },
            "grain": ask.grain, "from": ask.from, "to": ask.to, "by": ask.by,
        });
        if let Some(target) = m.target {
            out["target"] = json!(target);
        }
        if let Some(goal) = m.sla.as_ref().and_then(|s| s.goal) {
            out["sla_goal"] = json!(goal);
        }
        Ok(out)
    }

    /// First rows of an object or of one table of a source: `{ columns: [{ name, kind }], rows: [[…]], total }`.
    pub fn preview(&self, source: &Source, table: &str, limit: i64) -> Result<Value, String> {
        let info = self.table_of(source, table)?;
        let pg = source.kind == "postgres";
        let cols: Vec<String> = info
            .columns
            .iter()
            .map(|c| {
                let q = format!("t.{}", crate::data::util::ident(&c.name));
                if pg && c.kind != "number" {
                    format!("({q})::text")
                } else if pg {
                    format!("({q})::float8")
                } else {
                    q
                }
            })
            .collect();
        let tsql = if pg {
            info.sql.clone()
        } else {
            crate::data::util::ident(&info.sql)
        };
        let sql = format!(
            "SELECT {} FROM {tsql} AS t LIMIT {}",
            if cols.is_empty() {
                "1".into()
            } else {
                cols.join(", ")
            },
            limit.clamp(1, 200)
        );
        let target = Target {
            dialect: if pg {
                Dialect::Postgres
            } else {
                Dialect::Sqlite
            },
            table: tsql,
            key: String::new(),
            fields: BTreeMap::new(),
            ai: BTreeMap::new(),
        };
        let nums: Vec<usize> = info
            .columns
            .iter()
            .enumerate()
            .filter(|(_, c)| c.kind == "number")
            .map(|(i, _)| i)
            .collect();
        let rows = self.run(&target, &sql, &[], &nums)?;
        Ok(
            json!({ "source": source.id, "table": info.name, "columns": info.columns, "rows": rows, "total": info.rows }),
        )
    }

    /// The `records` contract. AI property values come back as fields named `ai:<id>`.
    pub fn records(&self, object: &Object, args: &Value) -> Result<Value, String> {
        let (t, _) = self.target(object)?;
        let mut fields: Vec<String> = match args["columns"].as_array() {
            Some(a) => a
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect(),
            None => t
                .fields
                .keys()
                .cloned()
                .chain(t.ai.keys().map(|k| format!("ai:{k}")))
                .collect(),
        };
        fields.retain(|f| *f != object.key);
        fields.dedup();
        let filters: Vec<Filter> =
            serde_json::from_value(args["filters"].clone()).unwrap_or_default();
        let sort_field = args["sort"]["field"].as_str().or(args["sort"].as_str());
        let desc = args["sort"]["dir"].as_str() == Some("desc");
        let pg = t.dialect == Dialect::Postgres;
        // Postgres cannot join the plugin's AI values: they are added after the page is read.
        let (sql_fields, ai_later): (Vec<String>, Vec<String>) = if pg {
            fields.iter().cloned().partition(|f| !f.starts_with("ai:"))
        } else {
            (fields.clone(), vec![])
        };
        for f in &sql_fields {
            if !f.starts_with("ai:") && !t.fields.contains_key(f) {
                return Err(err("error.unknown_field"));
            }
        }
        let spec = RecordSpec {
            fields: &sql_fields,
            filters: &filters,
            sort: sort_field.map(|f| (f, desc)),
            q: args["q"].as_str(),
            limit: args["limit"].as_i64().unwrap_or(50),
            offset: args["offset"].as_i64().unwrap_or(0),
        };
        let ((rows_sql, rows_params), (count_sql, count_params)) = query::records(&t, &spec)?;
        let nums: Vec<usize> = sql_fields
            .iter()
            .enumerate()
            .filter(|(_, f)| t.fields.get(*f).map(|k| k == "number").unwrap_or(false))
            .map(|(i, _)| i + 1)
            .collect();
        let rows = self.run(&t, &rows_sql, &rows_params, &nums)?;
        let total = self
            .run(&t, &count_sql, &count_params, &[])
            .ok()
            .and_then(|r| {
                r.first()?
                    .first()?
                    .as_f64()
                    .or_else(|| r.first()?.first()?.as_str()?.parse().ok())
            })
            .unwrap_or(0.0);
        let keys: Vec<String> = rows
            .iter()
            .map(|r| {
                r[0].as_str()
                    .map(String::from)
                    .unwrap_or_else(|| r[0].to_string())
            })
            .collect();
        let mut later: HashMap<String, HashMap<String, String>> = HashMap::new();
        for f in &ai_later {
            let id = &f[3..];
            for v in self.store.ai_values(id, Some(&keys)) {
                if let Some(c) = v.current() {
                    later
                        .entry(f.clone())
                        .or_default()
                        .insert(v.key.clone(), c.to_string());
                }
            }
        }
        let out: Vec<Value> = rows
            .iter()
            .zip(&keys)
            .map(|(r, k)| {
                let mut o = Map::new();
                o.insert(object.key.clone(), r[0].clone());
                for (i, f) in sql_fields.iter().enumerate() {
                    o.insert(f.clone(), r.get(i + 1).cloned().unwrap_or(Value::Null));
                }
                for f in &ai_later {
                    o.insert(
                        f.clone(),
                        later
                            .get(f)
                            .and_then(|m| m.get(k))
                            .map(|s| json!(s))
                            .unwrap_or(Value::Null),
                    );
                }
                Value::Object(o)
            })
            .collect();
        let mut columns = vec![object.key.clone()];
        columns.extend(fields);
        Ok(
            json!({ "object": object.id, "key": object.key, "columns": columns, "rows": out, "total": total as i64 }),
        )
    }

    pub fn distinct(&self, object: &Object, field: &str, limit: i64) -> Result<Value, String> {
        let (t, _) = self.target(object)?;
        let (sql, params) = query::distinct(&t, field, limit)?;
        let rows = self.run(&t, &sql, &params, &[1])?;
        Ok(
            json!({ "values": rows.into_iter().map(|r| json!({ "value": r[0], "count": r[1] })).collect::<Vec<_>>() }),
        )
    }

    /// Rows that still need an AI value: `(key, input text)`. New rows only unless `all`.
    pub fn ai_inputs(
        &self,
        object: &Object,
        inputs: &[String],
        prop: &str,
        all: bool,
        limit: usize,
    ) -> Result<Vec<(String, String)>, String> {
        let (t, _) = self.target(object)?;
        for f in inputs {
            if !t.fields.contains_key(f) {
                return Err(err("error.unknown_field"));
            }
        }
        let done = if all {
            Default::default()
        } else {
            self.store.ai_keys(prop)
        };
        let order = object
            .time
            .as_ref()
            .filter(|c| t.fields.contains_key(*c))
            .map(|c| (c.as_str(), true));
        let mut out = Vec::new();
        let mut offset = 0;
        while out.len() < limit {
            let spec = RecordSpec {
                fields: inputs,
                filters: &[],
                sort: order,
                q: None,
                limit: 1000,
                offset,
            };
            let ((sql, params), _) = query::records(&t, &spec)?;
            let rows = self.run(&t, &sql, &params, &[])?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let key = r[0]
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| r[0].to_string());
                if key.is_empty() || key == "null" || done.contains(&key) {
                    continue;
                }
                let text: Vec<String> = inputs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, name)| {
                        let v = r.get(i + 1)?;
                        let s = v.as_str().map(String::from).unwrap_or_else(|| {
                            if v.is_null() {
                                String::new()
                            } else {
                                v.to_string()
                            }
                        });
                        (!s.trim().is_empty())
                            .then(|| format!("{name}: {}", crate::util::clip(&s, 1500)))
                    })
                    .collect();
                if !text.is_empty() {
                    out.push((key, text.join("\n")));
                }
                if out.len() >= limit {
                    break;
                }
            }
            offset += 1000;
            if offset > 200_000 {
                break;
            }
        }
        Ok(out)
    }
}

pub fn round(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(points: &[(&str, f64)], total: Option<f64>) -> Series {
        Series {
            points: points
                .iter()
                .map(|(t, v)| Point {
                    t: Some(t.to_string()),
                    by: None,
                    v: *v,
                })
                .collect(),
            total,
        }
    }

    #[test]
    fn derived_metrics_combine_matching_points() {
        let a = s(&[("2026-12-01", 3.0), ("2026-12-03", 1.0)], Some(4.0));
        let b = s(
            &[
                ("2026-12-01", 100.0),
                ("2026-12-02", 50.0),
                ("2026-12-03", 0.0),
            ],
            Some(150.0),
        );
        let r = combine("ratio", 100.0, &a, &b);
        assert_eq!(
            r.points,
            vec![
                Point {
                    t: Some("2026-12-01".into()),
                    by: None,
                    v: 3.0
                },
                Point {
                    t: Some("2026-12-02".into()),
                    by: None,
                    v: 0.0
                },
            ]
        );
        assert!((r.total.unwrap() - 4.0 / 150.0 * 100.0).abs() < 1e-9);
        let d = combine("diff", 1.0, &a, &b);
        assert_eq!(d.points.len(), 3);
        assert_eq!(d.points[0].v, -97.0);
        assert_eq!(combine("sum", 1.0, &a, &b).total, Some(154.0));
        assert_eq!(combine("ratio", 1.0, &a, &Series::default()).total, None);
    }

    #[test]
    fn lists_buckets_for_each_grain() {
        assert_eq!(
            buckets("day", "2026-12-30", "2027-01-01"),
            vec!["2026-12-30", "2026-12-31", "2027-01-01"]
        );
        assert_eq!(
            buckets("week", "2026-12-16", "2026-12-28"),
            vec!["2026-12-14", "2026-12-21", "2026-12-28"]
        );
        assert_eq!(
            buckets("month", "2026-11-15", "2027-01-02"),
            vec!["2026-11-01", "2026-12-01", "2027-01-01"]
        );
        assert_eq!(buckets("hour", "2026-12-21", "2026-12-21").len(), 24);
        assert_eq!(
            buckets("hour", "2026-12-21", "2026-12-21")[13],
            "2026-12-21T13:00"
        );
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        assert_eq!(
            default_range("day", today),
            ("2026-11-22".into(), "2026-12-21".into())
        );
        assert_eq!(default_range("week", today).0, "2026-10-05");
        assert_eq!(default_range("month", today).0, "2026-01-01");
    }
}
