use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One piece of evidence as it is shown and kept: `metric` with a value, or `doc` with a path.
/// App knowledge passages are `doc` with `source: "memory"` and `path: "memory:<id>"`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Evidence {
    pub kind: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Evidence collected before the model call. `id` is what the model cites (`m1`, `d2`, `k1`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ev {
    pub id: String,
    pub ev: Evidence,
    /// Passage text for documents and knowledge. Not kept in the result.
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Step {
    pub text: String,
    /// Checked steps go into the task body.
    pub on: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Opt {
    pub n: u32,
    pub title: String,
    pub why: String,
    pub evidence: Vec<Evidence>,
    pub steps: Vec<Step>,
    pub effect: String,
    pub risk: String,
    /// The task made from this option (`app.capture` reference).
    pub task: Option<String>,
    pub task_at: Option<String>,
    pub edited: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Idea {
    pub n: u32,
    pub idea: String,
    pub evidence: Vec<Evidence>,
    pub task: Option<String>,
    pub task_at: Option<String>,
}

/// Which evidence a run may use. `docs_all` uses every document scope that is switched on.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Scope {
    pub metrics: bool,
    pub knowledge: bool,
    pub docs_all: bool,
    pub docs: Vec<String>,
}

impl Default for Scope {
    fn default() -> Self {
        Scope {
            metrics: true,
            knowledge: true,
            docs_all: true,
            docs: vec![],
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AlertRef {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub at: String,
    pub text: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Source {
    /// An alert id.
    pub alert: Option<AlertRef>,
    /// Metric id or name.
    pub metric: String,
    pub metric_name: String,
    pub question: String,
    /// Ideas: more metrics used as evidence.
    pub extra_metrics: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Context {
    pub title: String,
    pub from: String,
    pub to: String,
    pub chips: Vec<Evidence>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rec {
    pub id: String,
    /// `recommend` or `ideas`.
    pub kind: String,
    pub at: String,
    /// `queued` (asked over MCP, the next tick runs it), `running`, `done`, `empty` (no option kept), `error`.
    pub status: String,
    pub error: Option<String>,
    pub source: Source,
    pub scope: Scope,
    pub context: Option<Context>,
    pub options: Vec<Opt>,
    pub ideas: Vec<Idea>,
    /// Options or ideas dropped for lack of evidence or for numbers not in the evidence.
    pub dropped: u32,
    /// Evidence ranges that could not be read: `metrics`, `docs`, `knowledge`.
    pub skipped: Vec<String>,
    /// `screen` or `mcp`.
    pub origin: String,
    pub lang: String,
    pub done_at: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Filter {
    pub field: String,
    pub op: String,
    pub values: Vec<String>,
}

/// A decision made again for every new record of one object.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Decision {
    pub id: String,
    pub name: String,
    pub object: String,
    pub object_name: String,
    pub filters: Vec<Filter>,
    /// Labels of the filters as shown on chips (`VOC 분류 환불 요청`).
    pub filter_labels: Vec<String>,
    /// Column shown as the record's title.
    pub title_field: String,
    /// Up to three more columns shown in the table.
    pub show: Vec<String>,
    pub show_labels: Vec<String>,
    pub choices: Vec<String>,
    /// What to weigh, in the person's words. Goes into the prompt.
    pub guide: String,
    pub created_at: String,
    pub updated_at: String,
    pub last_scan: Option<String>,
    pub scan_error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Alt {
    pub choice: String,
    pub confidence: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Suggest {
    pub choice: String,
    pub why: String,
    /// 0 to 100.
    pub confidence: f64,
    pub alts: Vec<Alt>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Judgment {
    pub decision: String,
    pub key: String,
    /// The record's time as the source wrote it.
    pub at: String,
    /// The record's fields when it was seen.
    pub row: Value,
    /// `pending`, `picked` (the suggestion), `fixed` (another choice).
    pub status: String,
    pub suggested: Option<Suggest>,
    pub chosen: Option<String>,
    pub decided_at: Option<String>,
}

pub fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}
