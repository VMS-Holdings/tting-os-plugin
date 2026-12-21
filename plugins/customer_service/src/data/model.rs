//! The documents the plugin keeps: sources, objects (ontology), AI properties, metrics, approvals.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SOURCE_KINDS: [&str; 5] = ["csv_file", "csv_url", "xlsx", "manual", "postgres"];
pub const COLUMN_KINDS: [&str; 3] = ["number", "text", "date"];
pub const PROPERTY_KINDS: [&str; 4] = ["number", "text", "date", "category"];
pub const AGGS: [&str; 6] = ["count", "sum", "avg", "count_distinct", "percentile", "sla"];
pub const PERCENTILES: [u32; 4] = [50, 90, 95, 99];
pub const GRAINS: [&str; 4] = ["hour", "day", "week", "month"];
pub const DERIVED_OPS: [&str; 3] = ["ratio", "diff", "sum"];
pub const FILTER_OPS: [&str; 11] = [
    "eq",
    "ne",
    "in",
    "not_in",
    "gt",
    "gte",
    "lt",
    "lte",
    "contains",
    "empty",
    "not_empty",
];
pub const AI_KINDS: [&str; 5] = ["classify", "sentiment", "summary", "yesno", "translate"];
pub const AI_RUNS: [&str; 3] = ["new", "daily", "manual"];

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Column {
    pub name: String,
    pub kind: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct TableInfo {
    /// Name people see: the CSV name, the sheet name, `schema.table` for Postgres.
    pub name: String,
    /// SQLite table (`d_<source>_<n>`) or Postgres `"schema"."table"`.
    pub sql: String,
    pub columns: Vec<Column>,
    pub rows: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub file_size: Option<u64>,
    /// Sheets imported from a workbook (empty = all).
    #[serde(default)]
    pub sheets: Vec<String>,
    /// `manual`, `daily` (CSV address, workbook re-read), `query` (Postgres).
    #[serde(default)]
    pub schedule: String,
    #[serde(default)]
    pub time: String,
    #[serde(default = "yes")]
    pub header: bool,
    #[serde(default)]
    pub schema: Option<String>,
    #[serde(default)]
    pub tables: Vec<TableInfo>,
    /// `ok`, `syncing`, `error`.
    pub status: String,
    #[serde(default)]
    pub progress: Option<u8>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub synced_at: Option<String>,
    pub added_at: String,
}

fn yes() -> bool {
    true
}

impl Source {
    pub fn rows(&self) -> i64 {
        self.tables.iter().map(|t| t.rows).sum()
    }
    pub fn table(&self, name: &str) -> Option<&TableInfo> {
        self.tables.iter().find(|t| t.name == name)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Property {
    pub column: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub group: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Relation {
    /// Column of this object that holds the key of `to`.
    pub column: String,
    pub to: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Object {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub source: String,
    pub table: String,
    pub key: String,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub status_column: Option<String>,
    #[serde(default)]
    pub states: Vec<String>,
    #[serde(default)]
    pub properties: Vec<Property>,
    #[serde(default)]
    pub relations: Vec<Relation>,
    #[serde(default)]
    pub updated_at: String,
}

impl Object {
    pub fn property(&self, column: &str) -> Option<&Property> {
        self.properties.iter().find(|p| p.column == column)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Category {
    pub value: String,
    #[serde(default)]
    pub rule: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct AiProperty {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub object: String,
    pub kind: String,
    pub inputs: Vec<String>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub categories: Vec<Category>,
    #[serde(default)]
    pub target_lang: Option<String>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub run: String,
    #[serde(default)]
    pub time: String,
    #[serde(default)]
    pub group: String,
    /// Values below this confidence go to the approval list.
    #[serde(default = "threshold")]
    pub threshold: f64,
    #[serde(default)]
    pub last_run_at: Option<String>,
    #[serde(default)]
    pub last_run_date: Option<String>,
    #[serde(default)]
    pub last_test: Option<Value>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub updated_at: String,
}

fn threshold() -> f64 {
    0.6
}

impl AiProperty {
    /// The values a kind allows; empty for free text (summary, translation).
    pub fn allowed(&self) -> Vec<String> {
        match self.kind.as_str() {
            "classify" => self.categories.iter().map(|c| c.value.clone()).collect(),
            "sentiment" => vec!["positive".into(), "neutral".into(), "negative".into()],
            "yesno" => vec!["yes".into(), "no".into()],
            _ => vec![],
        }
    }
    pub fn value_kind(&self) -> &'static str {
        match self.kind.as_str() {
            "summary" | "translate" => "text",
            _ => "category",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Filter {
    /// A column of the object, or `ai:<AI property id>`.
    pub field: String,
    pub op: String,
    #[serde(default)]
    pub values: Vec<Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Derived {
    pub op: String,
    pub a: String,
    pub b: String,
    #[serde(default = "one")]
    pub scale: f64,
}

fn one() -> f64 {
    1.0
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Sla {
    pub start: String,
    pub end: String,
    /// Met when end - start is at most this many minutes.
    pub minutes: f64,
    #[serde(default)]
    pub goal: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Metric {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `aggregate` or `derived`.
    #[serde(default)]
    pub calc: String,
    #[serde(default)]
    pub object: String,
    #[serde(default)]
    pub agg: String,
    #[serde(default)]
    pub percentile: Option<u32>,
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default)]
    pub filters: Vec<Filter>,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub grain: String,
    #[serde(default)]
    pub by: Vec<String>,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub good_direction: String,
    #[serde(default)]
    pub target: Option<f64>,
    #[serde(default)]
    pub sla: Option<Sla>,
    #[serde(default)]
    pub derived: Option<Derived>,
    #[serde(default)]
    pub updated_at: String,
}

impl Metric {
    /// Short label of how it is computed: `count`, `p90`, `sla`, `derived`.
    pub fn kind_label(&self) -> String {
        if self.calc == "derived" {
            return "derived".into();
        }
        match self.agg.as_str() {
            "percentile" => format!("p{}", self.percentile.unwrap_or(50)),
            a => a.to_string(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Approval {
    pub id: String,
    /// `low_confidence`, `fixed_value`, `criteria_change`, `metric_change`.
    pub kind: String,
    pub target: String,
    pub target_name: String,
    #[serde(default)]
    pub object_name: String,
    /// `me`, `agent`, `feedback`, `model`.
    pub requested_by: String,
    pub status: String,
    pub at: String,
    #[serde(default)]
    pub decided_at: Option<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub before: Value,
    #[serde(default)]
    pub after: Value,
    /// Record-level items: `[{ key, input, before, after, confidence }]`.
    #[serde(default)]
    pub items: Vec<Value>,
    #[serde(default)]
    pub test: Option<Value>,
}
