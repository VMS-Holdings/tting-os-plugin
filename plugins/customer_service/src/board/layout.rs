//! Dashboards on a 12-column grid with fixed row height. Panels sit where people put them (free layout);
//! overlaps are pushed down, nothing is pulled up.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const COLS: i64 = 12;
pub const KINDS: [&str; 4] = ["kpi", "trend", "breakdown", "table"];
pub const CHARTS: [&str; 4] = ["line", "bar", "area", "table"];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Opts {
    pub chart: String,
    pub target: bool,
    pub values: bool,
    pub legend: bool,
    pub by: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Panel {
    pub id: String,
    pub kind: String,
    pub metric: String,
    /// Table columns after `metric`.
    pub metrics: Vec<String>,
    /// Property a breakdown or table is split by.
    pub prop: String,
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    pub opts: Opts,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Dashboard {
    pub id: String,
    pub name: String,
    pub panels: Vec<Panel>,
    pub created_at: String,
    pub updated_at: String,
}

pub fn min_size(kind: &str) -> (i64, i64) {
    match kind {
        "kpi" => (2, 2),
        "table" => (4, 3),
        _ => (3, 3),
    }
}

fn overlaps(a: &Panel, b: &Panel) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// Clamps sizes into the grid and pushes overlapping panels down. Panels earlier in `first` keep their place.
pub fn normalize(panels: &mut Vec<Panel>, first: Option<&str>) {
    for p in panels.iter_mut() {
        if !KINDS.contains(&p.kind.as_str()) {
            p.kind = "kpi".into();
        }
        if !CHARTS.contains(&p.opts.chart.as_str()) {
            p.opts.chart = "line".into();
        }
        let (mw, mh) = min_size(&p.kind);
        p.w = p.w.clamp(mw, COLS);
        p.h = p.h.clamp(mh, 24);
        p.x = p.x.clamp(0, COLS - p.w);
        p.y = p.y.clamp(0, 10_000);
    }
    panels.sort_by_key(|p| (p.id.as_str() != first.unwrap_or("\0"), p.y, p.x));
    let mut placed: Vec<Panel> = Vec::with_capacity(panels.len());
    for mut p in panels.drain(..) {
        while let Some(y) = placed
            .iter()
            .filter(|q| overlaps(&p, q))
            .map(|q| q.y + q.h)
            .max()
        {
            p.y = y;
        }
        placed.push(p);
    }
    placed.sort_by_key(|p| (p.y, p.x));
    *panels = placed;
}

/// The first spot from the top where a `w` x `h` panel fits.
#[cfg_attr(not(test), allow(dead_code))]
pub fn free_spot(panels: &[Panel], w: i64, h: i64) -> (i64, i64) {
    let bottom = panels.iter().map(|p| p.y + p.h).max().unwrap_or(0);
    for y in 0..=bottom {
        for x in 0..=(COLS - w) {
            let probe = Panel {
                x,
                y,
                w,
                h,
                ..Default::default()
            };
            if !panels.iter().any(|q| overlaps(&probe, q)) {
                return (x, y);
            }
        }
    }
    (0, bottom)
}

/// Fields a metric can be split by: category columns and AI properties with fixed values.
pub fn split_fields(object: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = object["properties"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["kind"] == "category")
        .map(|p| {
            let col = p["column"].as_str().unwrap_or_default().to_string();
            let name = p["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&col)
                .to_string();
            (col, name)
        })
        .collect();
    for a in object["ai_properties"].as_array().into_iter().flatten() {
        if matches!(a["kind"].as_str(), Some("classify" | "sentiment" | "yesno")) {
            out.push((
                format!("ai:{}", a["id"].as_str().unwrap_or_default()),
                a["name"].as_str().unwrap_or_default().to_string(),
            ));
        }
    }
    out
}

fn panel(kind: &str, metric: &str, x: i64, y: i64, w: i64, h: i64) -> Panel {
    Panel {
        id: crate::util::new_id(),
        kind: kind.into(),
        metric: metric.into(),
        x,
        y,
        w,
        h,
        opts: Opts {
            chart: if kind == "breakdown" {
                "bar".into()
            } else {
                "line".into()
            },
            legend: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The starting layout of a new dashboard: up to 8 metric cards, a trend split by a property, a breakdown and a table.
pub fn default_panels(metrics: &[Value], objects: &[Value]) -> Vec<Panel> {
    let id = |m: &Value| m["id"].as_str().unwrap_or_default().to_string();
    let object_of = |m: &Value| {
        objects
            .iter()
            .find(|o| o["id"] == m["object"])
            .cloned()
            .unwrap_or(Value::Null)
    };
    let mut out = Vec::new();
    for (i, m) in metrics.iter().take(8).enumerate() {
        out.push(panel(
            "kpi",
            &id(m),
            (i as i64 % 4) * 3,
            (i as i64 / 4) * 2,
            3,
            2,
        ));
    }
    let Some(first) = metrics.first() else {
        return out;
    };
    let y = out.iter().map(|p| p.y + p.h).max().unwrap_or(0);
    let split = metrics
        .iter()
        .find(|m| m["by"].as_array().is_some_and(|b| !b.is_empty()));
    let trend_metric = metrics
        .iter()
        .find(|m| m["kind"] == "count")
        .or(split)
        .unwrap_or(first);
    let fields = split_fields(&object_of(trend_metric));
    let by = split
        .filter(|m| m["object"] == trend_metric["object"])
        .and_then(|m| m["by"][0].as_str().map(String::from))
        .or_else(|| {
            fields
                .iter()
                .find(|f| !f.0.starts_with("ai:"))
                .map(|f| f.0.clone())
        })
        .unwrap_or_default();
    let mut trend = panel("trend", &id(trend_metric), 0, y, 7, 5);
    trend.opts.by = by.clone();
    out.push(trend);
    let mut br = panel("breakdown", &id(trend_metric), 7, y, 5, 5);
    br.prop = fields
        .iter()
        .find(|f| f.0.starts_with("ai:"))
        .or_else(|| fields.iter().find(|f| f.0 != by))
        .or(fields.first())
        .map(|f| f.0.clone())
        .unwrap_or_default();
    out.push(br);
    if !by.is_empty() {
        let mut t = panel("table", &id(trend_metric), 0, y + 5, 12, 4);
        t.prop = by;
        t.metrics = metrics
            .iter()
            .filter(|m| {
                m["object"] == trend_metric["object"]
                    && m["id"] != trend_metric["id"]
                    && m["calc"] != "derived"
            })
            .take(4)
            .map(id)
            .collect();
        out.push(t);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn p(id: &str, x: i64, y: i64, w: i64, h: i64) -> Panel {
        Panel {
            id: id.into(),
            kind: "trend".into(),
            x,
            y,
            w,
            h,
            ..Default::default()
        }
    }

    #[test]
    fn pushes_overlaps_down_and_keeps_the_moved_panel() {
        let mut v = vec![p("a", 0, 0, 6, 3), p("b", 0, 1, 6, 3), p("c", 6, 0, 6, 3)];
        normalize(&mut v, None);
        let b = v.iter().find(|x| x.id == "b").unwrap();
        assert_eq!((b.x, b.y), (0, 3));
        // "b" was dragged onto "a": b stays, a moves below it.
        let mut v = vec![p("a", 0, 0, 6, 3), p("b", 0, 0, 6, 3)];
        normalize(&mut v, Some("b"));
        let a = v.iter().find(|x| x.id == "a").unwrap();
        assert_eq!(a.y, 3);
        // Free layout: a gap above a panel stays.
        let mut v = vec![p("a", 0, 6, 4, 3)];
        normalize(&mut v, None);
        assert_eq!(v[0].y, 6);
    }

    #[test]
    fn clamps_into_twelve_columns() {
        let mut v = vec![
            p("a", 10, -2, 6, 1),
            Panel {
                id: "k".into(),
                kind: "kpi".into(),
                x: 0,
                y: 0,
                w: 1,
                h: 1,
                ..Default::default()
            },
        ];
        normalize(&mut v, None);
        let a = v.iter().find(|x| x.id == "a").unwrap();
        assert_eq!((a.x, a.y, a.w, a.h), (6, 0, 6, 3));
        let k = v.iter().find(|x| x.id == "k").unwrap();
        assert_eq!((k.w, k.h), (2, 2));
        assert_eq!(free_spot(&v, 3, 2), (2, 0));
        assert_eq!(free_spot(&[p("full", 0, 0, 12, 2)], 3, 2), (0, 2));
    }

    #[test]
    fn default_layout_is_the_dense_grid() {
        let objects = vec![
            json!({ "id": "o1", "properties": [{ "column": "채널", "name": "채널", "kind": "category" }],
            "ai_properties": [{ "id": "a1", "name": "VOC 분류", "kind": "classify" }, { "id": "a2", "name": "요약", "kind": "summary" }] }),
        ];
        let metrics: Vec<Value> = (0..9)
            .map(|i| json!({ "id": format!("m{i}"), "object": "o1", "kind": if i == 0 { "count" } else { "avg" }, "calc": "aggregate",
                "by": if i == 1 { json!(["채널"]) } else { json!([]) } }))
            .collect();
        let v = default_panels(&metrics, &objects);
        assert_eq!(v.iter().filter(|p| p.kind == "kpi").count(), 8);
        let trend = v.iter().find(|p| p.kind == "trend").unwrap();
        assert_eq!(
            (
                trend.metric.as_str(),
                trend.opts.by.as_str(),
                trend.y,
                trend.w
            ),
            ("m0", "채널", 4, 7)
        );
        let br = v.iter().find(|p| p.kind == "breakdown").unwrap();
        assert_eq!((br.prop.as_str(), br.x), ("ai:a1", 7));
        let t = v.iter().find(|p| p.kind == "table").unwrap();
        assert_eq!(
            (t.prop.as_str(), t.y, t.w, t.metrics.len()),
            ("채널", 9, 12, 4)
        );
        let mut all = v.clone();
        normalize(&mut all, None);
        assert_eq!(
            all.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>(),
            v.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>()
        );
        assert!(default_panels(&[], &objects).is_empty());
    }
}
