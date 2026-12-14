//! Quant models and paper trading. Registry and ledger live in the plugin's SQLite file; external models in <data>/quant/models/.
//! Built-in models run in this process; GitHub models are fetched at a pinned commit and run with uv (no sandbox).
use crate::host::{Host, Run};
use crate::signals::{self, closes, percentiles};
use crate::store::{Store, read_json, write_atomic};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

pub const BUILTINS: [&str; 5] = [
    "momentum",
    "low_volatility",
    "near_high",
    "reversal",
    "trend",
];
const RUN_TIMEOUT_MS: u64 = 300_000;
const MAX_OUTPUT: u64 = 10 * 1024 * 1024;

fn d_slots() -> usize {
    4
}
fn d_rot() -> i64 {
    14
}
fn d_drop() -> usize {
    2
}
fn d_size() -> usize {
    10
}
fn d_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default = "d_slots")]
    pub active_slots: usize,
    #[serde(default = "d_rot")]
    pub rotation_days: i64,
    #[serde(default = "d_drop")]
    pub drop_bottom: usize,
    #[serde(default = "d_size")]
    pub portfolio_size: usize,
    #[serde(default)]
    pub models: Vec<ModelSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelSpec {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub entry: String,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(default = "d_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default)]
    pub description: String,
}

impl Default for Registry {
    fn default() -> Self {
        Registry {
            active_slots: d_slots(),
            rotation_days: d_rot(),
            drop_bottom: d_drop(),
            portfolio_size: d_size(),
            models: BUILTINS
                .iter()
                .map(|id| ModelSpec {
                    id: id.to_string(),
                    kind: "builtin".into(),
                    entry: String::new(),
                    deps: vec![],
                    enabled: true,
                    repo: None,
                    commit: None,
                    description: String::new(),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Portfolio {
    pub date: String,
    pub market: String,
    pub picks: Vec<(String, f64)>,
    #[serde(default)]
    pub last_ret: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Closed {
    pub opened: String,
    pub closed: String,
    pub market: String,
    pub ret: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelPaper {
    pub status: String,
    pub since: String,
    #[serde(default)]
    pub portfolios: Vec<Portfolio>,
    #[serde(default)]
    pub closed: Vec<Closed>,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Paper {
    #[serde(default)]
    pub models: BTreeMap<String, ModelPaper>,
    #[serde(default)]
    pub last_rotation: Option<String>,
    #[serde(default)]
    pub log: Vec<Value>,
}

fn days_between(a: &str, b: &str) -> Option<i64> {
    let a = NaiveDate::parse_from_str(a, "%Y-%m-%d").ok()?;
    let b = NaiveDate::parse_from_str(b, "%Y-%m-%d").ok()?;
    Some((b - a).num_days())
}

fn mean(xs: &[f64]) -> Option<f64> {
    (!xs.is_empty()).then(|| xs.iter().sum::<f64>() / xs.len() as f64)
}

impl Paper {
    /// Disabled models leave the active slots; empty slots take enabled models in registry order.
    pub fn ensure_active(&mut self, reg: &Registry, today: &str) {
        for (id, m) in self.models.iter_mut() {
            let on = reg.models.iter().any(|s| &s.id == id && s.enabled);
            if !on && m.status != "disabled" {
                m.status = "disabled".into();
            }
        }
        let mut active = self
            .models
            .values()
            .filter(|m| m.status == "active")
            .count();
        for s in reg.models.iter().filter(|s| s.enabled) {
            if active >= reg.active_slots {
                break;
            }
            let e = self.models.entry(s.id.clone()).or_default();
            if e.status != "active" && e.status != "bench" {
                e.status = "active".into();
                e.since = today.into();
                active += 1;
            }
        }
    }

    pub fn active(&self) -> Vec<String> {
        self.models
            .iter()
            .filter(|(_, m)| m.status == "active")
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// One portfolio per model, day and market: a second run on the same day replaces it.
    pub fn open(&mut self, model: &str, date: &str, market: &str, picks: Vec<(String, f64)>) {
        let m = self.models.entry(model.into()).or_default();
        m.portfolios
            .retain(|p| !(p.date == date && p.market == market));
        m.portfolios.push(Portfolio {
            date: date.into(),
            market: market.into(),
            picks,
            last_ret: Some(0.0),
        });
    }

    /// Marks open portfolios of this market at today's prices and closes those held `hold_days` or longer.
    pub fn mark(
        &mut self,
        today: &str,
        market: &str,
        prices: &HashMap<String, f64>,
        hold_days: i64,
    ) {
        for m in self.models.values_mut() {
            let mut keep = Vec::new();
            for mut p in std::mem::take(&mut m.portfolios) {
                if p.market != market {
                    keep.push(p);
                    continue;
                }
                let rets: Vec<f64> = p
                    .picks
                    .iter()
                    .filter(|(_, entry)| *entry > 0.0)
                    .filter_map(|(t, entry)| prices.get(t).map(|now| (now / entry - 1.0) * 100.0))
                    .collect();
                p.last_ret = mean(&rets).or(p.last_ret);
                if days_between(&p.date, today).unwrap_or(0) >= hold_days {
                    m.closed.push(Closed {
                        opened: p.date.clone(),
                        closed: today.into(),
                        market: p.market.clone(),
                        ret: p.last_ret.unwrap_or(0.0),
                    });
                } else {
                    keep.push(p);
                }
            }
            m.portfolios = keep;
            m.closed
                .retain(|c| days_between(&c.closed, today).unwrap_or(0) <= 120);
        }
    }

    /// Two-week paper return: mean of portfolios closed in the window, else mean of open ones.
    pub fn score_2w(&self, model: &str, today: &str, window: i64) -> Option<f64> {
        let m = self.models.get(model)?;
        let closed: Vec<f64> = m
            .closed
            .iter()
            .filter(|c| days_between(&c.closed, today).is_some_and(|d| d <= window))
            .map(|c| c.ret)
            .collect();
        mean(&closed).or_else(|| {
            mean(
                &m.portfolios
                    .iter()
                    .filter_map(|p| p.last_ret)
                    .collect::<Vec<_>>(),
            )
        })
    }

    /// Every `rotation_days`: bench the bottom `drop_bottom` active models and bring in waiting ones.
    pub fn rotate(&mut self, reg: &Registry, today: &str) -> Vec<Value> {
        let Some(last) = self.last_rotation.clone() else {
            self.last_rotation = Some(today.into());
            return vec![];
        };
        if days_between(&last, today).unwrap_or(0) < reg.rotation_days {
            return vec![];
        }
        self.last_rotation = Some(today.into());
        let active = self.active();
        // Waiting: enabled and not active; never-used models first, then those benched longest.
        let mut bench: Vec<(bool, String, String)> = reg
            .models
            .iter()
            .filter(|s| s.enabled && !active.contains(&s.id))
            .map(|s| {
                let m = self.models.get(&s.id);
                (
                    m.is_some(),
                    m.map(|m| m.since.clone()).unwrap_or_default(),
                    s.id.clone(),
                )
            })
            .collect();
        bench.sort();
        let n = reg.drop_bottom.min(bench.len()).min(active.len());
        if n == 0 {
            return vec![];
        }
        // A model with no score after a full period ranks last.
        let mut ranked: Vec<(f64, String)> = active
            .iter()
            .filter_map(|id| match self.score_2w(id, today, reg.rotation_days) {
                Some(s) => Some((s, id.clone())),
                None if days_between(&self.models[id].since, today).unwrap_or(0)
                    >= reg.rotation_days =>
                {
                    Some((f64::NEG_INFINITY, id.clone()))
                }
                None => None,
            })
            .collect();
        ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut events = Vec::new();
        for ((score, out), (_, _, inn)) in ranked.into_iter().take(n).zip(bench) {
            if let Some(o) = self.models.get_mut(&out) {
                o.status = "bench".into();
                o.since = today.into();
            }
            let i = self.models.entry(inn.clone()).or_default();
            i.status = "active".into();
            i.since = today.into();
            let e = json!({ "date": today, "out": out, "ret_2w": score.is_finite().then_some(score), "in": inn });
            self.log.push(e.clone());
            events.push(e);
        }
        if self.log.len() > 200 {
            self.log.drain(..self.log.len() - 200);
        }
        events
    }
}

pub fn valid_sha(c: &str) -> bool {
    c.len() == 40 && c.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Models come from GitHub only (`permissions.network` lists github.com), or a local `file://` repository.
pub fn valid_repo(r: &str) -> bool {
    (r.starts_with("https://github.com/") || r.starts_with("file://"))
        && !r.contains(char::is_whitespace)
}

fn valid_rel(p: &str) -> bool {
    let p = Path::new(p);
    !p.as_os_str().is_empty()
        && p.is_relative()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Every requirement line must pin `==` (continuation `--hash` lines are fine).
pub fn check_pinned(text: &str) -> Result<(), String> {
    for line in text.lines() {
        let l = line.split(" #").next().unwrap_or("").trim();
        let l = l.trim_end_matches('\\').trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with("--hash") {
            continue;
        }
        if l.starts_with('-') {
            return Err(format!("requirement options are not accepted: {l}"));
        }
        let spec = l.split(';').next().unwrap_or("");
        let spec = spec.split("--hash").next().unwrap_or("").trim();
        if !spec.contains("==") || spec.contains('*') {
            return Err(format!("not pinned with ==: {l}"));
        }
    }
    Ok(())
}

fn csv_field(v: &str) -> String {
    if v.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}

/// Model input: ticker,name,market_cap,price,idx,close — one line per daily bar, idx 0 is the oldest.
pub fn universe_csv(stocks: &[Value]) -> String {
    let n = |v: &Value| v.as_f64().map(|f| f.to_string()).unwrap_or_default();
    let mut s = String::from("ticker,name,market_cap,price,idx,close\n");
    for st in stocks {
        let Some(t) = st["ticker"].as_str() else {
            continue;
        };
        let head = format!(
            "{},{},{},{}",
            csv_field(t),
            csv_field(st["name"].as_str().unwrap_or("")),
            n(&st["market_cap"]),
            n(&st["price"])
        );
        for (i, c) in closes(st).iter().enumerate() {
            s += &format!("{head},{i},{c}\n");
        }
    }
    s
}

pub fn parse_signals(v: &Value) -> HashMap<String, f64> {
    v.get("signals")
        .or_else(|| v.get("scores"))
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_f64().filter(|f| f.is_finite()).map(|f| (k.clone(), f)))
                .collect()
        })
        .unwrap_or_default()
}

fn daily_returns(c: &[f64]) -> Vec<f64> {
    c.windows(2)
        .filter(|w| w[0] != 0.0)
        .map(|w| w[1] / w[0] - 1.0)
        .collect()
}

fn stdev(xs: &[f64]) -> Option<f64> {
    let m = mean(xs)?;
    Some((xs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / xs.len() as f64).sqrt())
}

/// Built-in model score from daily closes; larger means more bullish.
pub fn builtin_score(id: &str, c: &[f64]) -> Option<f64> {
    let n = c.len();
    let last = *c.last()?;
    match id {
        "momentum" if n >= 61 => {
            let r60 = c[n - 6] / c[n - 61] - 1.0;
            let vol = stdev(&daily_returns(&c[n - 21..]))?.max(1e-9);
            Some(r60 / (vol * 252f64.sqrt()))
        }
        "low_volatility" if n >= 61 => stdev(&daily_returns(&c[n - 61..])).map(|v| -v),
        "near_high" if n >= 60 => {
            let hi = c[n.saturating_sub(120)..]
                .iter()
                .copied()
                .fold(f64::MIN, f64::max);
            (hi > 0.0).then(|| last / hi)
        }
        "reversal" if n >= 6 => (c[n - 6] != 0.0).then(|| -(last / c[n - 6] - 1.0)),
        "trend" if n >= 60 => {
            let (a, b) = (signals::sma(c, 20)?, signals::sma(c, 60)?);
            (b != 0.0).then(|| a / b - 1.0)
        }
        _ => None,
    }
}

pub struct Quant<'a> {
    pub host: Option<&'a Host>,
    pub store: Store,
    pub windows: bool,
}

impl Quant<'_> {
    /// External model sources, venvs and work folders (files). Registry and ledger are in SQLite.
    fn dir(&self) -> PathBuf {
        self.store.quant_dir()
    }

    pub fn registry(&self) -> Registry {
        self.store
            .get("quant_registry")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    pub fn save_registry(&self, reg: &Registry) -> Result<(), String> {
        self.store.put(
            "quant_registry",
            &serde_json::to_value(reg).map_err(|e| e.to_string())?,
        )
    }

    pub fn paper(&self) -> Paper {
        self.store
            .get("quant_paper")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    fn save_paper(&self, p: &Paper) -> Result<(), String> {
        self.store.put(
            "quant_paper",
            &serde_json::to_value(p).map_err(|e| e.to_string())?,
        )
    }

    fn run(
        &self,
        cmd: &str,
        args: &[&str],
        cwd: Option<&Path>,
        env: Vec<(&str, String)>,
        timeout_ms: u64,
    ) -> Result<String, String> {
        let host = self.host.ok_or("no host")?;
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let r = host.run(
            cmd,
            &args,
            Run {
                cwd,
                env,
                timeout_ms,
            },
        )?;
        if r.code != 0 {
            return Err(format!(
                "{cmd} {}: {}",
                args.first().map_or("", |s| s.as_str()),
                r.tail()
            ));
        }
        Ok(r.stdout)
    }

    fn git(&self, args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
        self.run(
            "git",
            args,
            cwd,
            vec![("GIT_TERMINAL_PROMPT", "0".into())],
            300_000,
        )
    }

    fn head(&self, src: &Path) -> Option<String> {
        if !src.join(".git").exists() {
            return None;
        }
        self.git(&["rev-parse", "--verify", "HEAD^{commit}"], Some(src))
            .ok()
            .map(|s| s.trim().to_string())
    }

    fn fetch_pinned(&self, repo: &str, commit: &str, src: &Path) -> Result<(), String> {
        let tmp = src.with_extension("tmp");
        let _ = fs::remove_dir_all(&tmp);
        let t = tmp.to_string_lossy().to_string();
        self.git(
            &[
                "clone",
                "--quiet",
                "--filter=blob:none",
                "--no-checkout",
                repo,
                &t,
            ],
            None,
        )?;
        let checkout = [
            "-c",
            "advice.detachedHead=false",
            "checkout",
            "--quiet",
            commit,
        ];
        if self.git(&checkout, Some(&tmp)).is_err() {
            self.git(
                &["fetch", "--quiet", "--filter=blob:none", "origin", commit],
                Some(&tmp),
            )
            .map_err(|_| format!("commit {commit} is not in {repo}"))?;
            self.git(&checkout, Some(&tmp))?;
        }
        let head = self.head(&tmp).unwrap_or_default();
        if head != commit {
            let _ = fs::remove_dir_all(&tmp);
            return Err(format!("checked out {head}, expected {commit}"));
        }
        let _ = fs::remove_dir_all(src);
        fs::rename(&tmp, src).map_err(|e| e.to_string())
    }

    fn python(&self, venv: &Path) -> PathBuf {
        if self.windows {
            venv.join("Scripts").join("python.exe")
        } else {
            venv.join("bin").join("python")
        }
    }

    /// Source at the pinned commit and a per-model venv with pinned wheels. Returns (repo root, venv python).
    fn prepare(&self, m: &ModelSpec) -> Result<(PathBuf, PathBuf), String> {
        if !valid_id(&m.id) || !valid_rel(&m.entry) {
            return Err("invalid model id or entry".into());
        }
        let commit = m
            .commit
            .as_deref()
            .filter(|c| valid_sha(c))
            .ok_or("commit must be a 40-character sha")?;
        let repo = m
            .repo
            .as_deref()
            .filter(|r| valid_repo(r))
            .ok_or("repo must start with https://github.com/ or file://")?;
        let mdir = self.dir().join("models").join(&m.id);
        fs::create_dir_all(&mdir).map_err(|e| e.to_string())?;
        let src = mdir.join("src");
        if self.head(&src).as_deref() != Some(commit) {
            self.fetch_pinned(repo, commit, &src)?;
        }
        if !src.join(&m.entry).is_file() {
            return Err(format!("entry not found: {}", m.entry));
        }
        let req = src.join("requirements.txt");
        let req_text = fs::read_to_string(&req).unwrap_or_default();
        let deps_text = m.deps.join("\n");
        check_pinned(&deps_text)?;
        check_pinned(&req_text)?;
        let want = json!({ "commit": commit, "deps": deps_text, "requirements": req_text });
        let venv = mdir.join("venv");
        let python = self.python(&venv);
        let state_path = mdir.join("prepared.json");
        if read_json(&state_path).as_ref() != Some(&want) || !python.exists() {
            let _ = fs::remove_dir_all(&venv);
            let _ = fs::remove_file(&state_path);
            let v = venv.to_string_lossy().to_string();
            self.run("uv", &["venv", "-q", &v], None, vec![], 300_000)?;
            let has_req = req_text
                .lines()
                .any(|l| !l.trim().is_empty() && !l.trim().starts_with('#'));
            if !m.deps.is_empty() || has_req {
                let py = python.to_string_lossy().to_string();
                let r = req.to_string_lossy().to_string();
                // Wheels only, so no build script runs while installing.
                let mut args = vec![
                    "pip",
                    "install",
                    "-q",
                    "--python",
                    py.as_str(),
                    "--only-binary",
                    ":all:",
                ];
                args.extend(m.deps.iter().map(String::as_str));
                if has_req {
                    args.extend(["-r", r.as_str()]);
                }
                self.run("uv", &args, None, vec![], 900_000)?;
            }
            write_atomic(&state_path, want.to_string().as_bytes())?;
        }
        Ok((src, python))
    }

    fn run_external(
        &self,
        m: &ModelSpec,
        csv: &str,
        market: &str,
        date: &str,
    ) -> Result<HashMap<String, f64>, String> {
        let (root, python) = self.prepare(m)?;
        let work = self.dir().join("models").join(&m.id).join("work");
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let (inp, out) = (work.join("universe.csv"), work.join("signals.json"));
        fs::write(&inp, csv).map_err(|e| e.to_string())?;
        let w = work.to_string_lossy().to_string();
        let env = vec![
            ("HOME", w.clone()),
            ("USERPROFILE", w.clone()),
            ("TMPDIR", w.clone()),
            ("TEMP", w.clone()),
            ("TMP", w),
            ("LANG", "en_US.UTF-8".into()),
            ("PYTHONIOENCODING", "utf-8".into()),
            ("QUANT_MODEL", m.id.clone()),
            ("QUANT_MARKET", market.into()),
            ("QUANT_DATE", date.into()),
        ];
        let (py, r) = (
            python.to_string_lossy().to_string(),
            root.to_string_lossy().to_string(),
        );
        let entry = root.join(&m.entry).to_string_lossy().to_string();
        let (i, o) = (
            inp.to_string_lossy().to_string(),
            out.to_string_lossy().to_string(),
        );
        let args = [
            "run",
            "-q",
            "--no-project",
            "--python",
            &py,
            "--directory",
            &r,
            "--",
            "python",
            "-B",
            "-E",
            "-s",
            &entry,
            &i,
            &o,
        ];
        self.run("uv", &args, Some(&root), env, RUN_TIMEOUT_MS)?;
        let size = fs::metadata(&out)
            .map_err(|_| "the model wrote no signals.json".to_string())?
            .len();
        if size > MAX_OUTPUT {
            return Err(format!("signals.json is too large ({size} bytes)"));
        }
        let v: Value = serde_json::from_slice(&fs::read(&out).map_err(|e| e.to_string())?)
            .map_err(|_| "signals.json is not JSON".to_string())?;
        Ok(parse_signals(&v))
    }

    fn scores(
        &self,
        m: &ModelSpec,
        stocks: &[Value],
        csv: &str,
        market: &str,
        date: &str,
    ) -> Result<HashMap<String, f64>, String> {
        match m.kind.as_str() {
            "builtin" if BUILTINS.contains(&m.id.as_str()) => Ok(stocks
                .iter()
                .filter_map(|s| {
                    let score = builtin_score(&m.id, &closes(s)).filter(|v| v.is_finite())?;
                    Some((s["ticker"].as_str()?.to_string(), score))
                })
                .collect()),
            "github" => self.run_external(m, csv, market, date),
            k => Err(format!("unknown model kind {k}")),
        }
    }

    /// Runs active models, opens today's paper portfolios, marks and rotates.
    /// Returns per-ticker {model: {score, pct}} and the model board.
    pub fn run_all(
        &self,
        market: &str,
        date: &str,
        stocks: &[Value],
    ) -> Result<(HashMap<String, Value>, Vec<Value>), String> {
        fs::create_dir_all(self.dir()).map_err(|e| e.to_string())?;
        let reg = self.registry();
        let mut paper = self.paper();
        paper.ensure_active(&reg, date);
        let csv = universe_csv(stocks);
        let prices: HashMap<String, f64> = stocks
            .iter()
            .filter_map(|s| Some((s["ticker"].as_str()?.to_string(), s["price"].as_f64()?)))
            .collect();
        let mut per_stock: HashMap<String, Map<String, Value>> = HashMap::new();
        for id in paper.active() {
            let Some(spec) = reg.models.iter().find(|s| s.id == id) else {
                continue;
            };
            let result = self.scores(spec, stocks, &csv, market, date);
            let m = paper.models.entry(id.clone()).or_default();
            match result {
                Ok(mut scores) => {
                    scores.retain(|t, _| prices.contains_key(t));
                    m.last_error = None;
                    let pct = percentiles(&scores);
                    for (t, s) in &scores {
                        per_stock.entry(t.clone()).or_default().insert(
                            id.clone(),
                            json!({ "score": signals::clean(*s), "pct": signals::clean(pct[t]) }),
                        );
                    }
                    let mut top: Vec<(&String, &f64)> = scores.iter().collect();
                    top.sort_by(|a, b| b.1.total_cmp(a.1).then(a.0.cmp(b.0)));
                    let picks = top
                        .into_iter()
                        .take(reg.portfolio_size)
                        .filter_map(|(t, _)| prices.get(t).map(|p| (t.clone(), *p)))
                        .collect();
                    paper.open(&id, date, market, picks);
                }
                Err(e) => {
                    eprintln!("quant {id}: {e}");
                    m.last_error = Some(e);
                }
            }
        }
        paper.mark(date, market, &prices, reg.rotation_days);
        paper.rotate(&reg, date);
        paper.ensure_active(&reg, date);
        self.save_paper(&paper)?;
        let per_stock = per_stock
            .into_iter()
            .map(|(k, v)| (k, Value::Object(v)))
            .collect();
        Ok((per_stock, board(&paper, &reg, date)))
    }
}

/// Quant signal for one stock: mean percentile across the models that scored it.
pub fn stock_signal(models: Value) -> Value {
    let pcts: Vec<f64> = models
        .as_object()
        .map(|o| o.values().filter_map(|v| v["pct"].as_f64()).collect())
        .unwrap_or_default();
    let signal = mean(&pcts).map_or(0, signals::pct_signal);
    json!({ "signal": signal, "models": models })
}

pub fn board(paper: &Paper, reg: &Registry, today: &str) -> Vec<Value> {
    reg.models
        .iter()
        .map(|s| {
            let m = paper.models.get(&s.id);
            json!({
                "id": s.id, "kind": s.kind, "enabled": s.enabled, "description": s.description,
                "repo": s.repo, "commit": s.commit, "entry": s.entry,
                "status": if s.enabled { m.map_or("new".to_string(), |m| m.status.clone()) } else { "disabled".to_string() },
                "since": m.map(|m| m.since.clone()), "ret_2w": paper.score_2w(&s.id, today, reg.rotation_days).map(signals::clean),
                "open": m.map_or(0, |m| m.portfolios.len()), "closed": m.map_or(0, |m| m.closed.len()),
                "error": m.and_then(|m| m.last_error.clone()),
                "last_ret": m.and_then(|m| m.portfolios.last().and_then(|p| p.last_ret)).map(signals::clean),
            })
        })
        .collect()
}

pub fn rotation(paper: &Paper, reg: &Registry) -> Value {
    let next = paper
        .last_rotation
        .as_deref()
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        .map(|d| (d + chrono::Days::new(reg.rotation_days.max(0) as u64)).to_string());
    json!({
        "last": paper.last_rotation, "next": next, "every_days": reg.rotation_days,
        "drop_bottom": reg.drop_bottom, "active_slots": reg.active_slots, "portfolio_size": reg.portfolio_size,
        "log": paper.log.iter().rev().take(10).collect::<Vec<_>>(),
    })
}

/// Repository URL → model id (`owner-repo`, lower case).
pub fn id_from_repo(repo: &str) -> String {
    let path = repo.trim_end_matches('/').trim_end_matches(".git");
    let parts: Vec<&str> = path.rsplit('/').take(2).collect();
    let raw = parts
        .iter()
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    let id: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    id.chars().take(40).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(ids: &[&str]) -> Registry {
        Registry {
            active_slots: 2,
            models: ids
                .iter()
                .map(|id| ModelSpec {
                    id: id.to_string(),
                    kind: "builtin".into(),
                    entry: String::new(),
                    deps: vec![],
                    enabled: true,
                    repo: None,
                    commit: None,
                    description: String::new(),
                })
                .collect(),
            ..Registry::default()
        }
    }

    #[test]
    fn rotation_drops_the_bottom_models() {
        let r = Registry {
            drop_bottom: 1,
            ..reg(&["a", "b", "c"])
        };
        let mut p = Paper::default();
        p.ensure_active(&r, "2026-12-01");
        assert_eq!(p.active(), vec!["a", "b"]);
        assert!(p.rotate(&r, "2026-12-01").is_empty());
        let prices: HashMap<String, f64> =
            [("X".to_string(), 110.0), ("Y".to_string(), 90.0)].into();
        p.open("a", "2026-12-01", "kr", vec![("X".into(), 100.0)]);
        p.open("b", "2026-12-01", "kr", vec![("Y".into(), 100.0)]);
        p.mark("2026-12-15", "kr", &prices, 14);
        assert_eq!(p.models["a"].closed[0].ret.round(), 10.0);
        let events = p.rotate(&r, "2026-12-15");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["out"], "b");
        assert_eq!(events[0]["in"], "c");
        assert_eq!(p.active(), vec!["a", "c"]);
    }

    #[test]
    fn no_rotation_without_bench_and_disabled_leave() {
        let mut r = reg(&["a", "b"]);
        let mut p = Paper::default();
        p.ensure_active(&r, "2026-12-01");
        p.rotate(&r, "2026-12-01");
        assert!(p.rotate(&r, "2026-12-20").is_empty());
        r.models[0].enabled = false;
        p.ensure_active(&r, "2026-12-21");
        assert_eq!(p.models["a"].status, "disabled");
        assert_eq!(p.active(), vec!["b"]);
    }

    #[test]
    fn pinned_requirements() {
        assert!(check_pinned("numpy==2.1.3\n# c\npandas==2.2.3 ; python_version>'3'\n").is_ok());
        assert!(check_pinned("numpy>=2").is_err());
        assert!(check_pinned("-e git+https://x").is_err());
        assert!(check_pinned("numpy==2.*").is_err());
        assert!(valid_sha(&"a".repeat(40)));
        assert!(!valid_sha("main"));
        assert!(valid_repo("https://github.com/owner/repo.git"));
        assert!(valid_repo("file:///tmp/repo"));
        assert!(!valid_repo("https://gitlab.com/owner/repo.git"));
        assert!(!valid_repo("https://github.com.evil.example/x"));
        assert!(!valid_repo("https://github.com/a b"));
    }

    #[test]
    fn csv_and_signals_contract() {
        let stocks = vec![
            json!({ "ticker": "A,B", "name": "x\"y", "market_cap": 1e9, "price": 10.0, "closes": [1.0, 2.0] }),
        ];
        let csv = universe_csv(&stocks);
        assert_eq!(
            csv,
            "ticker,name,market_cap,price,idx,close\n\"A,B\",\"x\"\"y\",1000000000,10,0,1\n\"A,B\",\"x\"\"y\",1000000000,10,1,2\n"
        );
        let s = parse_signals(&json!({ "signals": { "A": 1.5, "B": "x", "C": null } }));
        assert_eq!(s.len(), 1);
        assert_eq!(parse_signals(&json!({ "scores": { "A": 1 } }))["A"], 1.0);
    }

    #[test]
    fn builtins_rank_rising_above_falling() {
        let up: Vec<f64> = (0..130)
            .map(|i| 100.0 * 1.01f64.powi(i) * (1.0 + 0.002 * (i % 2) as f64))
            .collect();
        let down: Vec<f64> = (0..130)
            .map(|i| 100.0 * 0.99f64.powi(i) * (1.0 + 0.002 * (i % 2) as f64))
            .collect();
        for id in ["momentum", "near_high", "trend"] {
            assert!(
                builtin_score(id, &up).unwrap() > builtin_score(id, &down).unwrap(),
                "{id}"
            );
        }
        assert!(
            builtin_score("reversal", &down).unwrap() > builtin_score("reversal", &up).unwrap()
        );
        assert!(builtin_score("low_volatility", &up).is_some());
        assert!(builtin_score("momentum", &up[..30]).is_none());
        assert_eq!(stock_signal(json!({ "m": { "pct": 90.0 } }))["signal"], 2);
        assert_eq!(stock_signal(json!({}))["signal"], 0);
    }

    #[test]
    fn ids_from_repos() {
        assert_eq!(
            id_from_repo("https://github.com/Owner/My.Model.git"),
            "owner-my-model"
        );
        assert!(valid_id(&id_from_repo("https://github.com/a/b/")));
        assert!(!valid_id("../x"));
    }
}
