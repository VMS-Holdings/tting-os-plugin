use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const KINDS: [&str; 7] = [
    "scheduled",
    "anomaly",
    "threshold",
    "report",
    "angry",
    "keyword_spike",
    "combo",
];
pub const CHECKS: [&str; 7] = [
    "hourly",
    "daily",
    "weekdays",
    "weekly",
    "instant",
    "monthly",
    "quarterly",
];
pub const GRAINS: [&str; 4] = ["hour", "day", "week", "month"];
/// Kinds that watch conversations through the CX section.
pub const CX_KINDS: [&str; 3] = ["angry", "keyword_spike", "combo"];
/// Parts a report can add from the CX section.
pub const REPORT_PARTS: [&str; 8] = [
    "voc_top", "keywords", "ltv", "staffing", "long_voc", "agents", "quotes", "qa_fail",
];
/// The parts a new report starts with (the screen fills the same list).
pub const REPORT_DEFAULT: [&str; 5] = ["voc_top", "keywords", "ltv", "staffing", "agents"];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Filter {
    pub field: String,
    pub op: String,
    #[serde(default)]
    pub values: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
#[derive(Default)]
pub struct Dest {
    pub slack: bool,
    pub task: bool,
    /// Project id for new tasks (`projects.list`). Empty: the app's default.
    pub project: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LastRun {
    pub at: String,
    /// `alert`, `ok`, `sent`, `no_data`, `not_enough`, `repeat_wait`, `error`, `duplicate`.
    pub outcome: String,
    pub alert: Option<String>,
    pub error: Option<String>,
    /// The Slack delivery failed: `error.slack_*`.
    pub slack_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    /// Metric ids. Anomaly and threshold rules use the first one.
    pub metrics: Vec<String>,
    pub filters: Vec<Filter>,
    /// Bucket the metric is compared in: `hour`, `day`, `week`.
    pub grain: String,
    /// Anomaly: number of earlier buckets in the average.
    pub baseline: u32,
    /// Anomaly: `stddev` (value is a multiple) or `percent` (signed change against the average).
    pub method: String,
    /// Anomaly with `stddev`: `up`, `down`, `both`.
    pub direction: String,
    /// Threshold: `gt` or `lt`.
    pub op: String,
    pub value: f64,
    pub check: String,
    /// `HH:MM` for daily, weekday and weekly checks.
    pub time: String,
    /// 1 = Monday .. 7 = Sunday, for weekly checks.
    pub weekday: u32,
    /// Hourly checks run only between these local times (`HH:MM`, `to` inclusive).
    pub window_from: String,
    pub window_to: String,
    /// IANA name. Empty: the computer's own zone.
    pub timezone: String,
    /// Hours before the same rule alerts again. 0: every period.
    pub repeat_hours: u32,
    pub dest: Dest,
    /// Report parts from the CX section (`REPORT_PARTS`).
    pub include: Vec<String>,
    /// Keyword spike and combined rules: the keyword to watch (empty: any), the rise in percent and the least count.
    pub keyword: String,
    pub kw_pct: f64,
    pub kw_min: i64,
    pub created_at: String,
    pub updated_at: String,
    /// Check slot already handled, so one slot runs once.
    pub last_slot: Option<String>,
    pub last_run: Option<LastRun>,
}

impl Default for Rule {
    fn default() -> Self {
        Rule {
            id: String::new(),
            name: String::new(),
            kind: "anomaly".into(),
            enabled: true,
            metrics: vec![],
            filters: vec![],
            grain: "day".into(),
            baseline: 14,
            method: "stddev".into(),
            direction: "both".into(),
            op: "gt".into(),
            value: 3.0,
            check: "daily".into(),
            time: "09:00".into(),
            weekday: 1,
            window_from: "09:00".into(),
            window_to: "22:00".into(),
            timezone: String::new(),
            repeat_hours: 24,
            dest: Dest::default(),
            include: vec![],
            keyword: String::new(),
            kw_pct: 50.0,
            kw_min: 10,
            created_at: String::new(),
            updated_at: String::new(),
            last_slot: None,
            last_run: None,
        }
    }
}

fn hhmm(s: &str) -> bool {
    chrono::NaiveTime::parse_from_str(s, "%H:%M").is_ok() && s.len() == 5
}

impl Rule {
    pub fn watches_one(&self) -> bool {
        self.kind == "anomaly" || self.kind == "threshold"
    }

    pub fn is_cx(&self) -> bool {
        CX_KINDS.contains(&self.kind.as_str())
    }

    /// Checks the definition. Errors are locale keys.
    pub fn validate(&mut self) -> Result<(), String> {
        self.name = self.name.trim().chars().take(120).collect();
        if self.name.is_empty() {
            return Err("error.need_name".into());
        }
        if !KINDS.contains(&self.kind.as_str()) {
            return Err("error.bad_kind".into());
        }
        self.metrics.retain(|m| !m.trim().is_empty());
        self.metrics.dedup();
        self.include.retain(|p| REPORT_PARTS.contains(&p.as_str()));
        self.include.dedup();
        if self.kind != "report" {
            self.include.clear();
        } else if self.include.is_empty() && self.metrics.is_empty() {
            self.include = REPORT_DEFAULT.iter().map(|p| p.to_string()).collect();
        }
        if matches!(self.kind.as_str(), "angry" | "keyword_spike") {
            self.metrics.clear();
        } else if self.metrics.is_empty() && !(self.kind == "report" && !self.include.is_empty()) {
            return Err("error.need_metric".into());
        }
        self.keyword = self.keyword.trim().chars().take(40).collect();
        if !self.kw_pct.is_finite() || self.kw_pct <= 0.0 {
            self.kw_pct = 50.0;
        }
        self.kw_min = self.kw_min.clamp(1, 100_000);
        if self.kind == "angry" {
            self.check = "instant".into();
            self.grain = "day".into();
        } else if self.check == "instant" {
            return Err("error.bad_check".into());
        }
        if (self.check == "monthly" || self.check == "quarterly")
            && !matches!(self.kind.as_str(), "report" | "scheduled")
        {
            return Err("error.bad_check".into());
        }
        if self.kind == "combo" {
            self.metrics.truncate(1);
            if !["gt", "lt"].contains(&self.op.as_str()) {
                return Err("error.bad_op".into());
            }
        }
        if self.watches_one() {
            self.metrics.truncate(1);
        } else {
            self.metrics.truncate(12);
            self.filters.clear();
        }
        if matches!(self.check.as_str(), "monthly" | "quarterly") {
            self.grain = "month".into();
        } else if self.grain == "month" {
            self.grain = "week".into();
        }
        if !GRAINS.contains(&self.grain.as_str()) || (!self.watches_one() && self.grain == "hour") {
            return Err("error.bad_grain".into());
        }
        if !CHECKS.contains(&self.check.as_str())
            || (!self.watches_one() && self.kind != "combo" && self.check == "hourly")
        {
            return Err("error.bad_check".into());
        }
        if !hhmm(&self.time) || !hhmm(&self.window_from) || !hhmm(&self.window_to) {
            return Err("error.bad_time".into());
        }
        if !(1..=7).contains(&self.weekday) {
            return Err("error.bad_time".into());
        }
        if !self.timezone.is_empty() && self.timezone.parse::<chrono_tz::Tz>().is_err() {
            return Err("error.bad_timezone".into());
        }
        if !self.value.is_finite() {
            return Err("error.bad_value".into());
        }
        match self.kind.as_str() {
            "anomaly" => {
                if !(2..=90).contains(&self.baseline) {
                    return Err("error.bad_baseline".into());
                }
                if !["stddev", "percent"].contains(&self.method.as_str()) {
                    return Err("error.bad_method".into());
                }
                if self.method == "stddev" && self.value <= 0.0 {
                    return Err("error.bad_value".into());
                }
                if self.method == "percent" && self.value == 0.0 {
                    return Err("error.bad_value".into());
                }
                if !["up", "down", "both"].contains(&self.direction.as_str()) {
                    self.direction = "both".into();
                }
            }
            "threshold" if !["gt", "lt"].contains(&self.op.as_str()) => {
                return Err("error.bad_op".into());
            }
            _ => {}
        }
        for f in &self.filters {
            if f.field.trim().is_empty() || f.op.trim().is_empty() {
                return Err("error.bad_filter".into());
            }
        }
        self.repeat_hours = self.repeat_hours.min(24 * 7);
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Delivery {
    /// `app`, `slack`, `task`.
    pub kind: String,
    pub ok: bool,
    pub at: String,
    pub error: Option<String>,
    /// Task ref from `app.capture`.
    pub r#ref: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Item {
    pub metric: String,
    pub name: String,
    pub unit: String,
    pub good_direction: String,
    pub value: Option<f64>,
    pub prev: Option<f64>,
    pub change_pct: Option<f64>,
    pub t: String,
    pub target: Option<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Basis {
    /// `stddev`, `percent`, `gt`, `lt`.
    pub method: String,
    pub limit: f64,
    pub mean: Option<f64>,
    pub sd: Option<f64>,
    pub n: usize,
    pub change_pct: Option<f64>,
    pub z: Option<f64>,
    pub direction: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Alert {
    pub id: String,
    pub rule: String,
    pub rule_name: String,
    pub kind: String,
    pub at: String,
    pub period: String,
    /// `new` or `acked`.
    pub status: String,
    pub acked_at: Option<String>,
    /// Watched metric (anomaly, threshold) or every metric (scheduled, report).
    pub items: Vec<Item>,
    pub basis: Option<Basis>,
    pub filters: Vec<Filter>,
    pub grain: String,
    pub baseline: u32,
    /// Three lines from the model (report) or the metric lines (scheduled).
    pub summary: Vec<String>,
    /// The message sent to Slack and the app notice, in the language of the moment it was raised.
    pub title: String,
    pub text: String,
    pub series: Vec<Point>,
    pub deliveries: Vec<Delivery>,
    pub timezone: String,
    pub manual: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Point {
    pub t: String,
    pub value: f64,
}

pub fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}
