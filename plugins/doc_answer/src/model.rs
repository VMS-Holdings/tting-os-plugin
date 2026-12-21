use serde::{Deserialize, Serialize};

/// A vault folder (`kind = "vault"`) or one added file (`kind = "file"`).
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Scope {
    pub id: String,
    pub kind: String,
    pub vault: Option<String>,
    pub folder: Option<String>,
    pub path: Option<String>,
    pub name: String,
    pub enabled: bool,
    /// `pending`, `indexing`, `ok`, `empty` (a file without text), `error`.
    pub status: String,
    pub error: Option<String>,
    pub changed: i64,
    pub scanned_at: Option<String>,
    pub indexed_at: Option<String>,
    pub added_at: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Doc {
    pub id: i64,
    pub scope: String,
    pub path: String,
    pub rel: String,
    pub hash: String,
    pub size: i64,
    pub mtime: i64,
    pub status: String,
    pub error: Option<String>,
    pub paras: i64,
}

/// A paragraph cut from a file. `loc` is where it is: a heading, `p:<page>` or `r:<first>-<last>` (CSV rows).
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Para {
    pub loc: String,
    pub text: String,
}

/// A paragraph found by a search.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Hit {
    pub id: i64,
    pub doc: i64,
    pub scope: String,
    pub loc: String,
    pub text: String,
    pub rel: String,
    pub path: String,
    pub score: f64,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Sentence {
    pub text: String,
    #[serde(default)]
    pub cites: Vec<usize>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Step {
    pub label: String,
    pub text: String,
    #[serde(default)]
    pub cites: Vec<usize>,
}

/// A numbered source of an answer. `kind` is `doc` or `memory` (app knowledge).
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Cite {
    pub n: usize,
    pub kind: String,
    pub rel: String,
    pub path: String,
    pub loc: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct KmsItem {
    pub id: String,
    pub kind: String,
    pub object: String,
    pub object_name: String,
    pub title: String,
    #[serde(default)]
    pub answer: Vec<Sentence>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub citations: Vec<Cite>,
    pub records: usize,
    #[serde(default)]
    pub record_keys: Vec<String>,
    #[serde(default)]
    pub query: String,
    /// `draft`, `saved`, `no_evidence`.
    pub status: String,
    pub saved_path: Option<String>,
    #[serde(default)]
    pub edited: bool,
    /// Task made from this item with `app.capture`.
    #[serde(default)]
    pub task_ref: Option<String>,
    pub at: String,
}
