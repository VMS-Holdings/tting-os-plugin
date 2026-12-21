//! SQL built from definitions, never from model text. Identifiers are quoted, values are bound.
//! Two dialects: the plugin's own SQLite file (imported sources) and Postgres (queried as needed).
use crate::data::model::{Filter, Sla};
use crate::data::util::ident;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dialect {
    Sqlite,
    Postgres,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Param {
    Text(String),
    Num(f64),
}

impl Param {
    pub fn as_text(&self) -> String {
        match self {
            Param::Text(s) => s.clone(),
            Param::Num(n) => n.to_string(),
        }
    }
}

/// What a query may read: the table, its key, the fields with their kinds, and AI properties of the object.
pub struct Target {
    pub dialect: Dialect,
    /// Already quoted: `"d_…"` or `"schema"."table"`.
    pub table: String,
    pub key: String,
    /// Column name → `number` | `text` | `date` | `category`.
    pub fields: BTreeMap<String, String>,
    /// AI property id → `text` | `category`.
    pub ai: BTreeMap<String, String>,
}

pub struct Builder<'a> {
    t: &'a Target,
    pub params: Vec<Param>,
    joins: Vec<String>,
    aliases: BTreeMap<String, String>,
}

pub fn err(key: &str) -> String {
    key.to_string()
}

impl<'a> Builder<'a> {
    pub fn new(t: &'a Target) -> Self {
        Builder {
            t,
            params: vec![],
            joins: vec![],
            aliases: BTreeMap::new(),
        }
    }

    fn mark(&mut self, p: Param, cast: &str) -> String {
        let pg_cast = match (&p, cast) {
            (_, "timestamp") => "::text::timestamp",
            (Param::Num(_), _) | (_, "float8") => "::text::float8",
            _ => "::text",
        };
        self.params.push(p);
        match self.t.dialect {
            Dialect::Sqlite => "?".into(),
            Dialect::Postgres => format!("${}{pg_cast}", self.params.len()),
        }
    }

    pub fn text(&mut self, s: &str) -> String {
        self.mark(Param::Text(s.to_string()), "text")
    }
    pub fn num(&mut self, n: f64) -> String {
        self.mark(Param::Num(n), "float8")
    }
    fn time(&mut self, s: &str) -> String {
        self.mark(Param::Text(s.to_string()), "timestamp")
    }

    /// Joins for AI properties come first in the SQL text, so they are declared before any other parameter.
    pub fn declare_ai(&mut self, fields: &[&str]) -> Result<(), String> {
        for f in fields {
            let Some(id) = f.strip_prefix("ai:") else {
                continue;
            };
            if !self.t.ai.contains_key(id) {
                return Err(err("error.unknown_field"));
            }
            if self.t.dialect == Dialect::Postgres {
                return Err(err("error.ai_on_postgres"));
            }
            if self.aliases.contains_key(id) {
                continue;
            }
            let alias = format!("a{}", self.aliases.len());
            let p = self.text(id);
            self.joins.push(format!(
                "LEFT JOIN \"ai_values\" AS {a} ON {a}.\"prop\" = {p} AND {a}.\"row_key\" = CAST(t.{k} AS TEXT)",
                a = ident(&alias),
                k = ident(&self.t.key),
            ));
            self.aliases.insert(id.to_string(), alias);
        }
        Ok(())
    }

    pub fn from(&self) -> String {
        let mut s = format!("FROM {} AS t", self.t.table);
        for j in &self.joins {
            s.push(' ');
            s.push_str(j);
        }
        s
    }

    /// `(expression, kind)` of a field.
    pub fn field(&self, f: &str) -> Result<(String, String), String> {
        if let Some(id) = f.strip_prefix("ai:") {
            let alias = self
                .aliases
                .get(id)
                .ok_or_else(|| err("error.unknown_field"))?;
            let a = ident(alias);
            return Ok((
                format!("coalesce({a}.\"fixed\", {a}.\"value\")"),
                self.t.ai[id].clone(),
            ));
        }
        let kind = self
            .t
            .fields
            .get(f)
            .ok_or_else(|| err("error.unknown_field"))?;
        Ok((format!("t.{}", ident(f)), kind.clone()))
    }

    fn as_number(&self, expr: &str) -> String {
        match self.t.dialect {
            Dialect::Sqlite => expr.to_string(),
            Dialect::Postgres => format!("({expr})::float8"),
        }
    }

    fn as_text(&self, expr: &str) -> String {
        match self.t.dialect {
            Dialect::Sqlite => expr.to_string(),
            Dialect::Postgres => format!("({expr})::text"),
        }
    }

    fn as_time(&self, expr: &str) -> String {
        match self.t.dialect {
            Dialect::Sqlite => expr.to_string(),
            Dialect::Postgres => format!("({expr})::timestamp"),
        }
    }

    pub fn bucket(&self, time_expr: &str, grain: &str) -> Result<String, String> {
        let e = time_expr;
        Ok(match (self.t.dialect, grain) {
            (Dialect::Sqlite, "hour") => format!("strftime('%Y-%m-%dT%H:00', {e})"),
            (Dialect::Sqlite, "day") => format!("date({e})"),
            (Dialect::Sqlite, "week") => {
                format!(
                    "date({e}, '-' || ((CAST(strftime('%w', {e}) AS INTEGER) + 6) % 7) || ' days')"
                )
            }
            (Dialect::Sqlite, "month") => format!("strftime('%Y-%m-01', {e})"),
            (Dialect::Postgres, "hour") => {
                format!("to_char(date_trunc('hour', ({e})::timestamp), 'YYYY-MM-DD\"T\"HH24:00')")
            }
            (Dialect::Postgres, g @ ("day" | "week" | "month")) => {
                format!("to_char(date_trunc('{g}', ({e})::timestamp), 'YYYY-MM-DD')")
            }
            _ => return Err(err("error.bad_grain")),
        })
    }

    fn value(&mut self, v: &Value, kind: &str) -> String {
        let n = v
            .as_f64()
            .or_else(|| v.as_str().and_then(crate::data::util::parse_number));
        match (kind, n) {
            ("number", Some(n)) => self.num(n),
            _ => {
                let s = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                self.text(&s)
            }
        }
    }

    /// One condition. Comparison of a number field binds numbers; everything else compares as text.
    pub fn condition(&mut self, f: &Filter) -> Result<String, String> {
        let (expr, kind) = self.field(&f.field)?;
        let numeric = kind == "number";
        let lhs = if numeric {
            self.as_number(&expr)
        } else {
            self.as_text(&expr)
        };
        let first = f.values.first().cloned().unwrap_or(Value::Null);
        Ok(match f.op.as_str() {
            "empty" => format!("({expr} IS NULL OR {} = '')", self.as_text(&expr)),
            "not_empty" => format!("({expr} IS NOT NULL AND {} <> '')", self.as_text(&expr)),
            "eq" => format!("{lhs} = {}", self.value(&first, &kind)),
            "ne" => format!("({expr} IS NULL OR {lhs} <> {})", self.value(&first, &kind)),
            "in" | "not_in" => {
                if f.values.is_empty() {
                    return Ok(if f.op == "in" {
                        "1 = 0".into()
                    } else {
                        "1 = 1".into()
                    });
                }
                let marks: Vec<String> = f.values.iter().map(|v| self.value(v, &kind)).collect();
                if f.op == "in" {
                    format!("{lhs} IN ({})", marks.join(", "))
                } else {
                    format!("({expr} IS NULL OR {lhs} NOT IN ({}))", marks.join(", "))
                }
            }
            op @ ("gt" | "gte" | "lt" | "lte") => {
                let sym = match op {
                    "gt" => ">",
                    "gte" => ">=",
                    "lt" => "<",
                    _ => "<=",
                };
                if kind == "date" {
                    let s = first.as_str().unwrap_or_default().to_string();
                    let m = self.time(&s);
                    format!("{} {sym} {m}", self.as_time(&expr))
                } else {
                    let n = first
                        .as_f64()
                        .or_else(|| first.as_str().and_then(crate::data::util::parse_number))
                        .ok_or_else(|| err("error.bad_filter"))?;
                    let m = self.num(n);
                    format!("{} {sym} {m}", self.as_number(&expr))
                }
            }
            "contains" => {
                let s = first
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| first.to_string());
                let pat = format!(
                    "%{}%",
                    s.replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                );
                let m = self.text(&pat);
                match self.t.dialect {
                    Dialect::Sqlite => format!("{expr} LIKE {m} ESCAPE '\\'"),
                    Dialect::Postgres => format!("({expr})::text ILIKE {m} ESCAPE '\\'"),
                }
            }
            _ => return Err(err("error.bad_filter")),
        })
    }

    pub fn range(
        &mut self,
        time_expr: &str,
        from: Option<&str>,
        to_excl: Option<&str>,
    ) -> Vec<String> {
        let t = self.as_time(time_expr);
        let mut out = vec![format!("{time_expr} IS NOT NULL")];
        if let Some(f) = from {
            let m = self.time(f);
            out.push(format!("{t} >= {m}"));
        }
        if let Some(to) = to_excl {
            let m = self.time(to);
            out.push(format!("{t} < {m}"));
        }
        out
    }

    fn minutes_between(&self, start: &str, end: &str) -> String {
        match self.t.dialect {
            Dialect::Sqlite => format!("((julianday({end}) - julianday({start})) * 1440.0)"),
            Dialect::Postgres => {
                format!("(EXTRACT(EPOCH FROM (({end})::timestamp - ({start})::timestamp)) / 60.0)")
            }
        }
    }
}

/// The aggregate part of a metric query.
pub struct AggSpec<'a> {
    pub agg: &'a str,
    pub percentile: Option<u32>,
    pub field: Option<&'a str>,
    pub sla: Option<&'a Sla>,
    pub filters: &'a [Filter],
    pub time: Option<&'a str>,
    pub from: Option<&'a str>,
    pub to_excl: Option<&'a str>,
    /// `None` = one total over the whole range.
    pub grain: Option<&'a str>,
    pub by: Option<&'a str>,
}

pub struct Built {
    pub sql: String,
    pub params: Vec<Param>,
    /// SQLite has no percentile function: the query returns the values and the caller computes it.
    pub raw_values: bool,
    pub has_t: bool,
    pub has_by: bool,
}

pub fn aggregate(t: &Target, s: &AggSpec) -> Result<Built, String> {
    let mut b = Builder::new(t);
    let mut used: Vec<&str> = s.filters.iter().map(|f| f.field.as_str()).collect();
    used.extend(s.field);
    used.extend(s.by);
    b.declare_ai(&used)?;

    let needs_time = s.grain.is_some() || s.from.is_some() || s.to_excl.is_some();
    let time_expr = match s.time {
        Some(tc) => Some(b.field(tc)?.0),
        None if needs_time => return Err(err("error.no_time")),
        None => None,
    };
    let mut select = Vec::new();
    let mut group = Vec::new();
    if let Some(g) = s.grain {
        select.push(format!(
            "{} AS t",
            b.bucket(time_expr.as_deref().unwrap_or_default(), g)?
        ));
        group.push("1".to_string());
    }
    if let Some(by) = s.by {
        let (e, _) = b.field(by)?;
        select.push(format!("coalesce({}, '') AS b", b.as_text(&e)));
        group.push(format!("{}", group.len() + 1));
    }
    let mut wheres: Vec<String> = Vec::new();
    let value_expr = |b: &Builder| -> Result<String, String> {
        let f = s.field.ok_or_else(|| err("error.need_field"))?;
        let (e, kind) = b.field(f)?;
        if kind != "number" {
            return Err(err("error.need_number"));
        }
        Ok(b.as_number(&e))
    };
    let mut raw = false;
    let agg = match s.agg {
        "count" => match s.field {
            Some(f) => format!("count({})", b.field(f)?.0),
            None => "count(*)".into(),
        },
        "sum" => format!("sum({})", value_expr(&b)?),
        "avg" => format!("avg({})", value_expr(&b)?),
        "count_distinct" => {
            let f = s.field.ok_or_else(|| err("error.need_field"))?;
            format!("count(DISTINCT {})", b.as_text(&b.field(f)?.0))
        }
        "percentile" => {
            let p = s.percentile.unwrap_or(50);
            if !crate::data::model::PERCENTILES.contains(&p) {
                return Err(err("error.bad_percentile"));
            }
            let x = value_expr(&b)?;
            match t.dialect {
                Dialect::Postgres => format!(
                    "percentile_cont({}) WITHIN GROUP (ORDER BY {x})",
                    p as f64 / 100.0
                ),
                Dialect::Sqlite => {
                    raw = true;
                    wheres.push(format!("{x} IS NOT NULL"));
                    x
                }
            }
        }
        "sla" => {
            let sla = s.sla.ok_or_else(|| err("error.need_sla"))?;
            let (start, sk) = b.field(&sla.start)?;
            let (end, ek) = b.field(&sla.end)?;
            if sk != "date" || ek != "date" {
                return Err(err("error.need_date"));
            }
            wheres.push(format!("{start} IS NOT NULL AND {end} IS NOT NULL"));
            let mins = b.minutes_between(&start, &end);
            // A literal, not a parameter: it sits in SELECT, before the AI joins' parameters in the text.
            if !sla.minutes.is_finite() || sla.minutes < 0.0 {
                return Err(err("error.need_sla"));
            }
            let m = format!("{:.4}", sla.minutes);
            format!("avg(CASE WHEN {mins} <= {m} THEN 100.0 ELSE 0.0 END)")
        }
        _ => return Err(err("error.bad_agg")),
    };
    select.push(if raw {
        format!("{agg} AS v")
    } else {
        match t.dialect {
            Dialect::Sqlite => format!("{agg} AS v"),
            Dialect::Postgres => format!("({agg})::float8 AS v"),
        }
    });

    let from = b.from();
    if let Some(te) = &time_expr
        && needs_time
    {
        let r = b.range(te, s.from, s.to_excl);
        wheres.extend(r);
    }
    for f in s.filters {
        let c = b.condition(f)?;
        wheres.push(c);
    }
    let mut sql = format!("SELECT {} {from}", select.join(", "));
    if !wheres.is_empty() {
        sql.push_str(&format!(" WHERE {}", wheres.join(" AND ")));
    }
    if raw {
        if !group.is_empty() {
            sql.push_str(&format!(" ORDER BY {}", group.join(", ")));
        }
    } else if !group.is_empty() {
        sql.push_str(&format!(
            " GROUP BY {} ORDER BY {}",
            group.join(", "),
            group.join(", ")
        ));
    }
    Ok(Built {
        sql,
        params: b.params,
        raw_values: raw,
        has_t: s.grain.is_some(),
        has_by: s.by.is_some(),
    })
}

/// Linear interpolation between closest ranks, the same as Postgres `percentile_cont`.
pub fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = p.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    Some(sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64))
}

pub struct RecordSpec<'a> {
    pub fields: &'a [String],
    pub filters: &'a [Filter],
    pub sort: Option<(&'a str, bool)>,
    pub q: Option<&'a str>,
    pub limit: i64,
    pub offset: i64,
}

/// One SQL text and its bound values.
pub type Sql = (String, Vec<Param>);

/// `(rows query, count query)`. The rows query returns the key first, then each field as text or number.
pub fn records(t: &Target, s: &RecordSpec) -> Result<(Sql, Sql), String> {
    let build = |count: bool| -> Result<Sql, String> {
        let mut b = Builder::new(t);
        let mut used: Vec<&str> = s.filters.iter().map(|f| f.field.as_str()).collect();
        if !count {
            used.extend(s.fields.iter().map(String::as_str));
            used.extend(s.sort.map(|x| x.0));
        }
        b.declare_ai(&used)?;
        let select = if count {
            "count(*)".to_string()
        } else {
            let mut cols = vec![format!(
                "{} AS k",
                b.as_text(&format!("t.{}", ident(&t.key)))
            )];
            for f in s.fields {
                let (e, kind) = b.field(f)?;
                cols.push(if kind == "number" {
                    b.as_number(&e)
                } else {
                    b.as_text(&e)
                });
            }
            cols.join(", ")
        };
        let from = b.from();
        let mut wheres = Vec::new();
        for f in s.filters {
            wheres.push(b.condition(f)?);
        }
        if let Some(q) = s.q.map(str::trim).filter(|q| !q.is_empty()) {
            let texts: Vec<String> = t
                .fields
                .iter()
                .filter(|(_, k)| *k == "text" || *k == "category")
                .map(|(n, _)| n.clone())
                .collect();
            if !texts.is_empty() {
                let mut ors = Vec::new();
                for n in texts {
                    ors.push(b.condition(&Filter {
                        field: n,
                        op: "contains".into(),
                        values: vec![Value::String(q.into())],
                    })?);
                }
                wheres.push(format!("({})", ors.join(" OR ")));
            }
        }
        let mut sql = format!("SELECT {select} {from}");
        if !wheres.is_empty() {
            sql.push_str(&format!(" WHERE {}", wheres.join(" AND ")));
        }
        if !count {
            match s.sort {
                Some((f, desc)) => {
                    let (e, _) = b.field(f)?;
                    let dir = if desc { "DESC" } else { "ASC" };
                    sql.push_str(&format!(" ORDER BY {e} {dir} NULLS LAST, 1"));
                }
                None => sql.push_str(" ORDER BY 1"),
            }
            let l = s.limit.clamp(1, 1000);
            let o = s.offset.max(0);
            sql.push_str(&format!(" LIMIT {l} OFFSET {o}"));
        }
        Ok((sql, b.params))
    };
    Ok((build(false)?, build(true)?))
}

/// Most frequent values of one field, for filter choices.
pub fn distinct(t: &Target, field: &str, limit: i64) -> Result<(String, Vec<Param>), String> {
    let mut b = Builder::new(t);
    b.declare_ai(&[field])?;
    let (e, _) = b.field(field)?;
    let v = b.as_text(&e);
    let from = b.from();
    Ok((
        format!(
            "SELECT {v} AS v, count(*) AS n {from} WHERE {e} IS NOT NULL GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT {}",
            limit.clamp(1, 500)
        ),
        b.params,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(d: Dialect) -> Target {
        let mut fields = BTreeMap::new();
        for (n, k) in [
            ("id", "text"),
            ("at", "date"),
            ("closed", "date"),
            ("channel", "category"),
            ("mins", "number"),
            ("say \"hi\"", "text"),
        ] {
            fields.insert(n.to_string(), k.to_string());
        }
        let mut ai = BTreeMap::new();
        ai.insert("p1".to_string(), "category".to_string());
        Target {
            dialect: d,
            table: if d == Dialect::Sqlite {
                "\"d_x_1\"".into()
            } else {
                "\"public\".\"tickets\"".into()
            },
            key: "id".into(),
            fields,
            ai,
        }
    }

    fn spec<'a>(
        agg: &'a str,
        field: Option<&'a str>,
        filters: &'a [Filter],
        grain: Option<&'a str>,
        by: Option<&'a str>,
    ) -> AggSpec<'a> {
        AggSpec {
            agg,
            percentile: Some(90),
            field,
            sla: None,
            filters,
            time: Some("at"),
            from: Some("2026-12-01"),
            to_excl: Some("2026-12-15"),
            grain,
            by,
        }
    }

    #[test]
    fn builds_sqlite_sum_by_day_with_bound_filters() {
        let filters = vec![
            Filter {
                field: "channel".into(),
                op: "in".into(),
                values: vec![json!("chat"), json!("mail")],
            },
            Filter {
                field: "mins".into(),
                op: "gt".into(),
                values: vec![json!("5")],
            },
        ];
        let b = aggregate(
            &target(Dialect::Sqlite),
            &spec("sum", Some("mins"), &filters, Some("day"), Some("channel")),
        )
        .unwrap();
        assert_eq!(
            b.sql,
            "SELECT date(t.\"at\") AS t, coalesce(t.\"channel\", '') AS b, sum(t.\"mins\") AS v FROM \"d_x_1\" AS t \
             WHERE t.\"at\" IS NOT NULL AND t.\"at\" >= ? AND t.\"at\" < ? AND t.\"channel\" IN (?, ?) AND t.\"mins\" > ? \
             GROUP BY 1, 2 ORDER BY 1, 2"
        );
        assert_eq!(
            b.params,
            vec![
                Param::Text("2026-12-01".into()),
                Param::Text("2026-12-15".into()),
                Param::Text("chat".into()),
                Param::Text("mail".into()),
                Param::Num(5.0)
            ]
        );
        assert!(!b.raw_values);
    }

    #[test]
    fn builds_postgres_with_numbered_casts_and_percentile() {
        let filters = vec![Filter {
            field: "channel".into(),
            op: "eq".into(),
            values: vec![json!("x'); DROP TABLE t; --")],
        }];
        let b = aggregate(
            &target(Dialect::Postgres),
            &spec("percentile", Some("mins"), &filters, Some("week"), None),
        )
        .unwrap();
        assert_eq!(
            b.sql,
            "SELECT to_char(date_trunc('week', (t.\"at\")::timestamp), 'YYYY-MM-DD') AS t, \
             (percentile_cont(0.9) WITHIN GROUP (ORDER BY (t.\"mins\")::float8))::float8 AS v FROM \"public\".\"tickets\" AS t \
             WHERE t.\"at\" IS NOT NULL AND (t.\"at\")::timestamp >= $1::text::timestamp AND (t.\"at\")::timestamp < $2::text::timestamp \
             AND (t.\"channel\")::text = $3::text GROUP BY 1 ORDER BY 1"
        );
        assert!(!b.sql.contains("DROP"));
        assert_eq!(b.params[2], Param::Text("x'); DROP TABLE t; --".into()));
    }

    #[test]
    fn sqlite_percentile_returns_values_for_the_caller() {
        let b = aggregate(
            &target(Dialect::Sqlite),
            &spec("percentile", Some("mins"), &[], Some("day"), None),
        )
        .unwrap();
        assert!(b.raw_values);
        assert!(
            b.sql
                .starts_with("SELECT date(t.\"at\") AS t, t.\"mins\" AS v")
        );
        assert!(b.sql.ends_with("ORDER BY 1"));
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0], 0.5), Some(2.5));
        assert_eq!(percentile(&[10.0], 0.9), Some(10.0));
        assert_eq!(
            percentile(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0], 0.9),
            Some(9.1)
        );
        assert_eq!(percentile(&[], 0.9), None);
    }

    #[test]
    fn sla_compares_minutes_between_two_times() {
        let sla = Sla {
            start: "at".into(),
            end: "closed".into(),
            minutes: 60.0,
            goal: Some(95.0),
        };
        let mut s = spec("sla", None, &[], None, None);
        s.sla = Some(&sla);
        let lite = aggregate(&target(Dialect::Sqlite), &s).unwrap();
        assert!(lite.sql.contains("avg(CASE WHEN ((julianday(t.\"closed\") - julianday(t.\"at\")) * 1440.0) <= 60.0000 THEN 100.0 ELSE 0.0 END) AS v"));
        assert!(lite.sql.contains("<= 60.0000 THEN"));
        let pg = aggregate(&target(Dialect::Postgres), &s).unwrap();
        assert!(pg.sql.contains("(EXTRACT(EPOCH FROM ((t.\"closed\")::timestamp - (t.\"at\")::timestamp)) / 60.0) <= 60.0000 THEN"));
        let bad = Sla {
            start: "mins".into(),
            end: "closed".into(),
            minutes: 1.0,
            goal: None,
        };
        s.sla = Some(&bad);
        assert_eq!(
            aggregate(&target(Dialect::Sqlite), &s).err().as_deref(),
            Some("error.need_date")
        );
    }

    #[test]
    fn groups_by_every_grain_in_both_dialects() {
        for (g, lite, pg) in [
            (
                "hour",
                "strftime('%Y-%m-%dT%H:00', t.\"at\")",
                "to_char(date_trunc('hour', (t.\"at\")::timestamp), 'YYYY-MM-DD\"T\"HH24:00')",
            ),
            (
                "day",
                "date(t.\"at\")",
                "to_char(date_trunc('day', (t.\"at\")::timestamp), 'YYYY-MM-DD')",
            ),
            (
                "week",
                "date(t.\"at\", '-' || ((CAST(strftime('%w', t.\"at\") AS INTEGER) + 6) % 7) || ' days')",
                "to_char(date_trunc('week', (t.\"at\")::timestamp), 'YYYY-MM-DD')",
            ),
            (
                "month",
                "strftime('%Y-%m-01', t.\"at\")",
                "to_char(date_trunc('month', (t.\"at\")::timestamp), 'YYYY-MM-DD')",
            ),
        ] {
            let tl = target(Dialect::Sqlite);
            assert_eq!(Builder::new(&tl).bucket("t.\"at\"", g).unwrap(), lite);
            let tp = target(Dialect::Postgres);
            assert_eq!(Builder::new(&tp).bucket("t.\"at\"", g).unwrap(), pg);
        }
        let t = target(Dialect::Sqlite);
        assert!(Builder::new(&t).bucket("x", "year").is_err());
    }

    #[test]
    fn real_sqlite_buckets_weeks_on_monday() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        let t = target(Dialect::Sqlite);
        let e = Builder::new(&t)
            .bucket("'2026-12-20 10:00:00'", "week")
            .unwrap();
        let wk: String = c
            .query_row(&format!("SELECT {e}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(wk, "2026-12-14");
        let e = Builder::new(&t).bucket("'2026-12-21'", "week").unwrap();
        let wk: String = c
            .query_row(&format!("SELECT {e}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(wk, "2026-12-21");
    }

    #[test]
    fn ai_fields_join_first_and_refuse_postgres() {
        let filters = vec![Filter {
            field: "ai:p1".into(),
            op: "eq".into(),
            values: vec![json!("refund")],
        }];
        let b = aggregate(
            &target(Dialect::Sqlite),
            &spec("count", None, &filters, None, Some("ai:p1")),
        )
        .unwrap();
        assert!(b.sql.contains("LEFT JOIN \"ai_values\" AS \"a0\" ON \"a0\".\"prop\" = ? AND \"a0\".\"row_key\" = CAST(t.\"id\" AS TEXT)"));
        assert_eq!(b.params[0], Param::Text("p1".into()));
        assert_eq!(b.params.last(), Some(&Param::Text("refund".into())));
        let pg = aggregate(
            &target(Dialect::Postgres),
            &spec("count", None, &filters, None, None),
        );
        assert_eq!(pg.err().as_deref(), Some("error.ai_on_postgres"));
        let unknown = vec![Filter {
            field: "nope".into(),
            op: "eq".into(),
            values: vec![json!(1)],
        }];
        assert_eq!(
            aggregate(
                &target(Dialect::Sqlite),
                &spec("count", None, &unknown, None, None)
            )
            .err()
            .as_deref(),
            Some("error.unknown_field")
        );
        assert_eq!(
            aggregate(
                &target(Dialect::Sqlite),
                &spec("sum", Some("channel"), &[], None, None)
            )
            .err()
            .as_deref(),
            Some("error.need_number")
        );
    }

    #[test]
    fn quotes_odd_column_names_and_pages_records() {
        let fields = vec!["say \"hi\"".to_string(), "mins".to_string()];
        let s = RecordSpec {
            fields: &fields,
            filters: &[],
            sort: Some(("mins", true)),
            q: Some("50%"),
            limit: 5000,
            offset: 10,
        };
        let ((rows, params), (count, _)) = records(&target(Dialect::Sqlite), &s).unwrap();
        assert!(rows.starts_with(
            "SELECT t.\"id\" AS k, t.\"say \"\"hi\"\"\", t.\"mins\" FROM \"d_x_1\" AS t WHERE ("
        ));
        assert!(rows.ends_with("ORDER BY t.\"mins\" DESC NULLS LAST, 1 LIMIT 1000 OFFSET 10"));
        assert!(params.contains(&Param::Text("%50\\%%".into())));
        assert!(count.starts_with("SELECT count(*) FROM"));
        let (d, _) = distinct(&target(Dialect::Postgres), "channel", 20).unwrap();
        assert_eq!(
            d,
            "SELECT (t.\"channel\")::text AS v, count(*) AS n FROM \"public\".\"tickets\" AS t WHERE t.\"channel\" IS NOT NULL GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT 20"
        );
    }
}
