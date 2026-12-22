//! What the CX section keeps: conversations, people, help desk connections, settings and quality criteria.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const CONNECTORS: [&str; 3] = ["channeltalk", "zendesk", "freshdesk"];
pub const CHANNELS: [&str; 6] = ["chat", "kakao", "email", "phone", "web", "other"];
pub const AXES: [&str; 3] = ["q_type", "service_type", "customer_type"];
pub const SCHEDULES: [&str; 5] = ["5m", "15m", "hourly", "daily", "manual"];

/// One conversation as a help desk or CSV gives it, before the derived columns.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ticket {
    pub source: String,
    pub ext_id: String,
    pub channel: String,
    pub status: String,
    pub tags: Vec<String>,
    pub customer_key: String,
    pub customer_name: Option<String>,
    pub customer_email: Option<String>,
    pub customer_phone: Option<String>,
    /// `customer` (inbound) or `agent` (outbound).
    pub first_speaker: String,
    /// Account ids (`<source>:<agent id>`).
    pub start_agent: String,
    pub end_agent: String,
    pub created_at: String,
    pub updated_at: String,
    pub first_response_at: Option<String>,
    pub resolved_at: Option<String>,
    pub closed_at: Option<String>,
    pub last_message_at: Option<String>,
    pub reopens: i64,
    /// Handling minutes the source measured itself (call time and wrap-up).
    pub work_min: Option<f64>,
    pub csat: Option<f64>,
    pub csat_comment: Option<String>,
    pub subject: String,
    pub body: String,
    pub product: String,
    /// The conversation in its help desk, when the source gives what the address needs.
    pub url: String,
}

impl Ticket {
    pub fn id(&self) -> String {
        format!("{}:{}", self.source, self.ext_id)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Message {
    pub at: String,
    /// `customer`, `agent`, `bot`, `system`.
    pub sender: String,
    pub account: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Account {
    pub id: String,
    pub source: String,
    pub ext_id: String,
    pub name: String,
    pub email: String,
    /// `agent`, `bot`, `system`.
    pub kind: String,
    pub person: String,
    pub excluded: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Person {
    pub id: String,
    pub name: String,
    /// `inhouse` or `outsource`.
    pub affiliation: String,
    pub vendor: String,
    pub excluded: bool,
}

/// What one sync call brought back.
#[derive(Clone, Debug, Default)]
pub struct Batch {
    pub tickets: Vec<(Ticket, Vec<Message>)>,
    pub accounts: Vec<Account>,
    /// Ids the source says were deleted.
    pub deleted: Vec<String>,
    /// Ids this page listed, changed or not.
    pub seen: Vec<String>,
    /// Ids the source no longer has open and gives no details of.
    pub ended: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Connector {
    pub kind: String,
    pub enabled: bool,
    /// Zendesk subdomain, Freshdesk domain (without `.zendesk.com` / `.freshdesk.com`).
    pub domain: String,
    /// Zendesk agent email.
    pub email: String,
    pub schedule: String,
    /// Days fetched by the first sync.
    pub first_days: u32,
    /// `idle`, `syncing`, `rate_wait`, `error`, `ok`.
    pub status: String,
    pub error: Option<String>,
    /// Resume point: a cursor, a page token or an `updated_since` time, whatever the source uses.
    pub cursor: Value,
    pub next_at: Option<String>,
    pub synced_at: Option<String>,
    pub tickets: i64,
    pub added_at: String,
}

impl Default for Connector {
    fn default() -> Self {
        Connector {
            kind: String::new(),
            enabled: false,
            domain: String::new(),
            email: String::new(),
            schedule: "5m".into(),
            first_days: 90,
            status: "idle".into(),
            error: None,
            cursor: Value::Null,
            next_at: None,
            synced_at: None,
            tickets: 0,
            added_at: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Run {
    pub id: String,
    pub connector: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub status: String,
    pub new_rows: i64,
    pub updated_rows: i64,
    pub manual: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// A conversation without a close event is closed this many hours after its last message.
    pub close_after_hours: f64,
    /// Labour cost of one agent per month and the minutes one agent works in a month (22 days x 450).
    pub labor_cost: f64,
    pub work_minutes: f64,
    /// Customer-facing hours per agent per day, working days per week and the share lost to meetings and breaks.
    pub hours_per_day: f64,
    pub days_per_week: f64,
    pub shrinkage_pct: f64,
    /// Agents on the team. 0: the people who answered in the period.
    pub headcount: i64,
    /// Conversations one agent handles at once, by channel.
    pub concurrency: BTreeMap<String, f64>,
    /// Working minutes one conversation takes, by channel. Empty until the person fills it in.
    pub handle_minutes: BTreeMap<String, f64>,
    /// The same for one person (person id), over the channel's value.
    pub person_minutes: BTreeMap<String, f64>,
    /// Account id to `person_minutes`; filled in by the store.
    #[serde(skip)]
    pub account_minutes: BTreeMap<String, f64>,
    /// Words counted in what customers wrote. `None`: the list in the texts.
    pub risk_words: Option<Vec<String>>,
    /// First response target in minutes, by channel.
    pub sla_minutes: BTreeMap<String, f64>,
    /// `end` (closing agent) or `start` (first agent) gets the conversation.
    pub agent_basis: String,
    /// A QA average from fewer checks than this is shown grey.
    pub qa_min_checks: i64,
    pub qa_low: f64,
    /// Keyword spike: change at least this percent and at least this many conversations.
    pub spike_pct: f64,
    pub spike_min: i64,
    pub currency: String,
    /// LTV: a customer counts as gone only once this many days have passed since the conversation without an order.
    pub ltv_days: f64,
}

impl Default for Settings {
    fn default() -> Self {
        let m = |pairs: &[(&str, f64)]| pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        Settings {
            close_after_hours: 1.0,
            labor_cost: 2_500_000.0,
            work_minutes: 9_900.0,
            hours_per_day: 7.5,
            days_per_week: 5.0,
            shrinkage_pct: 15.0,
            headcount: 0,
            concurrency: m(&[
                ("chat", 3.0),
                ("kakao", 3.0),
                ("email", 1.0),
                ("phone", 1.0),
                ("web", 1.0),
                ("other", 1.0),
            ]),
            handle_minutes: BTreeMap::new(),
            person_minutes: BTreeMap::new(),
            account_minutes: BTreeMap::new(),
            risk_words: None,
            sla_minutes: m(&[
                ("chat", 5.0),
                ("kakao", 5.0),
                ("email", 120.0),
                ("phone", 10.0 / 60.0),
                ("web", 120.0),
                ("other", 120.0),
            ]),
            agent_basis: "end".into(),
            qa_min_checks: 20,
            qa_low: 75.0,
            spike_pct: 50.0,
            spike_min: 10,
            currency: "KRW".into(),
            ltv_days: 90.0,
        }
    }
}

impl Settings {
    pub fn concurrency_of(&self, channel: &str) -> f64 {
        self.concurrency
            .get(channel)
            .copied()
            .filter(|v| *v >= 1.0)
            .unwrap_or(1.0)
    }
    /// Working minutes of one conversation the source did not measure.
    pub fn handle_of(&self, channel: &str, account: &str) -> Option<f64> {
        self.account_minutes
            .get(account)
            .or_else(|| self.handle_minutes.get(channel))
            .copied()
    }
    pub fn sla_of(&self, channel: &str) -> Option<f64> {
        self.sla_minutes.get(channel).copied().filter(|v| *v > 0.0)
    }
    pub fn clean(&mut self) {
        let d = Settings::default();
        self.ltv_days = if self.ltv_days.is_finite() && self.ltv_days >= 1.0 {
            self.ltv_days.min(730.0)
        } else {
            d.ltv_days
        };
        let pos = |v: f64, dflt: f64| if v.is_finite() && v > 0.0 { v } else { dflt };
        self.close_after_hours = pos(self.close_after_hours, d.close_after_hours).min(72.0);
        self.labor_cost = if self.labor_cost.is_finite() && self.labor_cost >= 0.0 {
            self.labor_cost
        } else {
            d.labor_cost
        };
        self.work_minutes = pos(self.work_minutes, d.work_minutes);
        self.hours_per_day = pos(self.hours_per_day, d.hours_per_day).min(24.0);
        self.days_per_week = pos(self.days_per_week, d.days_per_week).min(7.0);
        self.shrinkage_pct = self.shrinkage_pct.clamp(0.0, 90.0);
        self.headcount = self.headcount.clamp(0, 10_000);
        if !["end", "start"].contains(&self.agent_basis.as_str()) {
            self.agent_basis = "end".into();
        }
        self.handle_minutes.retain(|c, v| {
            CHANNELS.contains(&c.as_str()) && v.is_finite() && *v > 0.0 && *v <= 1440.0
        });
        self.person_minutes
            .retain(|_, v| v.is_finite() && *v > 0.0 && *v <= 1440.0);
        if let Some(w) = &mut self.risk_words {
            let mut out: Vec<String> = vec![];
            for x in w.iter() {
                let x = crate::util::clip(x.trim(), 30);
                if !x.is_empty() && !out.contains(&x) {
                    out.push(x);
                }
            }
            out.truncate(40);
            *w = out;
        }
        self.qa_min_checks = self.qa_min_checks.clamp(1, 1000);
        self.qa_low = self.qa_low.clamp(0.0, 100.0);
        self.spike_pct = pos(self.spike_pct, d.spike_pct);
        self.spike_min = self.spike_min.max(1);
        for c in CHANNELS {
            self.concurrency.entry(c.into()).or_insert(1.0);
            self.sla_minutes.entry(c.into()).or_insert(120.0);
        }
    }
}

/// One quality criterion. `bands` says what each score range means; examples guide the model and people.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Criterion {
    pub id: String,
    pub name: String,
    pub rule: String,
    pub weight: f64,
    pub good: String,
    pub bad: String,
    pub bands: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct QaCriteria {
    pub version: i64,
    pub saved_at: String,
    pub items: Vec<Criterion>,
    pub forbidden: Vec<String>,
    /// Points taken off per forbidden phrase.
    pub penalty: f64,
    /// The model decides from the context whether a listed phrase is really forbidden there.
    pub context: bool,
    /// `all`, `angry`, or a channel.
    pub target: String,
    /// `closed` (each closed conversation) or `manual`.
    pub start: String,
    /// Earlier versions: `{ version, saved_at }`.
    pub history: Vec<Value>,
}

impl Default for QaCriteria {
    fn default() -> Self {
        QaCriteria {
            version: 0,
            saved_at: String::new(),
            items: vec![],
            forbidden: vec![],
            penalty: 10.0,
            context: true,
            target: "all".into(),
            start: "closed".into(),
            history: vec![],
        }
    }
}

/// One item of a QA result. `edited` items keep the person's score when the model checks again.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct QaItem {
    pub criterion: String,
    pub name: String,
    pub score: f64,
    pub max: f64,
    pub reason: String,
    /// Message numbers (`seq`) the score rests on.
    pub evidence: Vec<i64>,
    pub edited: bool,
    pub model_score: Option<f64>,
}

/// Type lists per axis. `suggested` lists came from the model and wait for the person.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Types {
    pub q_type: Vec<String>,
    pub service_type: Vec<String>,
    pub customer_type: Vec<String>,
    pub suggested: bool,
    pub updated_at: String,
}

impl Types {
    pub fn of(&self, axis: &str) -> &[String] {
        match axis {
            "service_type" => &self.service_type,
            "customer_type" => &self.customer_type,
            _ => &self.q_type,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.q_type.is_empty() && self.service_type.is_empty() && self.customer_type.is_empty()
    }
}
