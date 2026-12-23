//! Find blogs from the person's interests. The model only suggests addresses; the plugin reads each one itself and
//! keeps those whose feed opens, and nothing is added until the person ticks it.
use crate::fetch::{self, Facts, Miss, Reach};
use crate::generate::language_name;
use crate::store::{Source, now, url_id};
use crate::text::{clip, domain};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// How many sources the model is asked for, and how many of its answers are read.
pub const ASK_FOR: usize = 20;
const READ_AT_MOST: usize = 30;
/// Addresses checked at once, and the longest the whole check may take.
const CHECK_AT_ONCE: usize = 6;
const CHECK_WITHIN: Duration = Duration::from_secs(120);
/// A feed with no post for this many days is marked as resting and left unticked.
pub const STALE_DAYS: i64 = 180;
const RECENT_TITLES: usize = 5;
const TITLE_MAX: usize = 120;
pub const INTERESTS_MAX: usize = 500;
pub const MODEL_TIMEOUT_S: u64 = 120;
/// A reason shorter than this many characters says nothing.
const REASON_MIN: usize = 8;
/// 1995-01-01: no feed post is older.
const EARLIEST_POST: i64 = 788_918_400;

/// Hosts that rebuild a feed for a site that has none.
const BRIDGES: [&str; 9] = [
    "rsshub.app",
    "rss.app",
    "fetchrss.com",
    "politepol.com",
    "feed43.com",
    "openrss.org",
    "morss.it",
    "kill-the-newsletter.com",
    "feedless.org",
];
/// Hosts that serve a site's own feed from another domain.
const FEED_HOSTS: [&str; 19] = [
    "feedburner.com",
    "google.com",
    "substack.com",
    "medium.com",
    "buttondown.com",
    "buttondown.email",
    "beehiiv.com",
    "ghost.io",
    "wordpress.com",
    "blogspot.com",
    "typepad.com",
    "tumblr.com",
    "hashnode.dev",
    "squarespace.com",
    "libsyn.com",
    "anchor.fm",
    "transistor.fm",
    "simplecast.com",
    "megaphone.fm",
];

/// One checked feed, as the screen lists it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub id: String,
    pub title: String,
    /// The address the feed was found from.
    pub url: String,
    pub feed_url: String,
    pub latest_at: Option<String>,
    /// Posts a day over the span the feed covers.
    pub per_day: Option<f64>,
    pub recent: Vec<String>,
    /// One line from the model, written from `recent` alone. Empty when it gave none.
    #[serde(default)]
    pub reason: String,
    /// `busy` · `stale` · `undated` · `mirror`
    pub flags: Vec<String>,
    /// Ticked when the list opens: none of busy, stale or undated.
    pub checked: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Research {
    pub interests: String,
    pub at: String,
    /// `done` or `failed`.
    pub status: String,
    pub error: Option<String>,
    /// Suggested addresses left out: no feed, did not open, or already followed.
    pub dropped: usize,
    pub candidates: Vec<Found>,
}

impl Research {
    pub fn failed(interests: &str, error: &str) -> Self {
        Research {
            interests: interests.into(),
            at: now(),
            status: "failed".into(),
            error: Some(error.into()),
            ..Default::default()
        }
    }
}

/// A source the model named. Only `url` is used; the rest is read from the feed.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub name: String,
    pub url: String,
}

pub struct Input<'a> {
    pub interests: &'a str,
    pub lang: &'a str,
    pub max_shorts: i64,
    pub sources: &'a [Source],
    pub reach: Reach,
    pub now: DateTime<Utc>,
}

/// `ask(system, input, schema)` is `host.model_json`.
pub type Ask<'a> = &'a (dyn Fn(String, Value, Value) -> Result<Value, String> + Sync);

fn cjk(lang: &str) -> bool {
    matches!(lang, "ko" | "ja" | "zh-Hans")
}

fn reason_max(lang: &str) -> usize {
    if cjk(lang) { 80 } else { 140 }
}

pub fn ask_prompt(lang: &str) -> String {
    format!(
        "A reader tells you what they want to follow. Suggest up to {ASK_FOR} blogs, newsletters with a web archive, \
research lab blogs or paper listings that publish about it.\n\
Rules:\n\
- Only sources you are confident exist. Never make up an address. If you are not sure of the address, leave the source out. Fewer is fine.\n\
- url is the blog's home page or its feed address, exactly as you know it, starting with https://.\n\
- Prefer sources that still publish and that have an RSS or Atom feed.\n\
- Leave out the sources listed in `already`.\n\
- Include sources written in {language} when good ones exist, and sources in English.\n\
For each source give name, url, about (what it covers, a short phrase) and fits (which part of the interests it matches).",
        language = language_name(lang),
    )
}

pub fn ask_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "sources": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "url": { "type": "string" },
                        "about": { "type": "string" },
                        "fits": { "type": "string" }
                    },
                    "required": ["name", "url", "about", "fits"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["sources"],
        "additionalProperties": false
    })
}

pub fn rank_prompt(lang: &str) -> String {
    format!(
        "You order feeds for a reader and say in {language} why each one fits.\n\
The input has the reader's interests and feeds that were just read, each with an id, its title and the titles of its latest posts.\n\
The post titles are the only evidence. Say nothing about a feed that its listed titles do not show: no reputation, no author, no history.\n\
For every feed return its id and reason: one line under {max} characters in {language} that names what the latest posts are about and which interest that matches. \
Every feed gets a reason. When the titles do not match the interests, the reason still names what the latest posts are about and says that it is apart from the interests.\n\
Order the feeds from the best match to the weakest. Return every id once.",
        language = language_name(lang),
        max = reason_max(lang),
    )
}

pub fn rank_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "feeds": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": { "id": { "type": "string" }, "reason": { "type": "string" } },
                    "required": ["id", "reason"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["feeds"],
        "additionalProperties": false
    })
}

/// Reads the model's suggestions. Anything that is not an http(s) address with a host is dropped, and an address
/// is kept once.
pub fn parse_asked(value: &Value) -> Vec<Asked> {
    let mut seen = HashSet::new();
    value["sources"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| {
            let raw = v["url"].as_str().or(v.as_str())?.trim();
            let url = url::Url::parse(raw)
                .ok()
                .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())?;
            let url = url.to_string();
            seen.insert(url_id(&url)).then(|| Asked {
                name: clip(v["name"].as_str().unwrap_or_default().trim(), TITLE_MAX),
                url,
            })
        })
        .take(READ_AT_MOST)
        .collect()
}

/// The part of a host that names its owner: the last two labels, or three under a second-level label such as
/// `co.kr`.
fn owner(host: &str) -> String {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    let second_level = n >= 3
        && labels[n - 1].len() == 2
        && [
            "co", "com", "org", "net", "ac", "go", "or", "ne", "edu", "gov",
        ]
        .contains(&labels[n - 2]);
    let keep = if second_level { 3 } else { 2 };
    labels[n.saturating_sub(keep)..].join(".")
}

fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url).ok()?.host_str().map(str::to_string)
}

/// A feed served from somewhere other than the site it says it belongs to: a bridge that rebuilds feeds, or a
/// third party's copy.
pub fn is_mirror(feed_url: &str, site: Option<&str>) -> bool {
    let Some(feed) = host_of(feed_url).map(|h| owner(&h)) else {
        return false;
    };
    if BRIDGES.contains(&feed.as_str()) {
        return true;
    }
    match site.and_then(host_of).map(|h| owner(&h)) {
        Some(site) => site != feed && !FEED_HOSTS.contains(&feed.as_str()),
        None => false,
    }
}

/// Posts a day over the time the feed covers; a feed whose posts fall within one day counts them all for that day.
pub fn per_day(dates: &[DateTime<Utc>]) -> Option<f64> {
    let (newest, oldest) = (dates.iter().max()?, dates.iter().min()?);
    if dates.len() < 2 {
        return None;
    }
    let days = (*newest - *oldest).num_seconds() as f64 / 86_400.0;
    Some(dates.len() as f64 / days.max(1.0))
}

/// A date a post can really have. Feeds give pages without a date year 1 or 1970, and a date far in the future
/// is a mistake; either would stretch the time the feed seems to cover.
fn plausible(at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    at.timestamp() >= EARLIEST_POST && at <= now + chrono::Duration::days(2)
}

/// What the screen shows for a feed: its latest post, how often it posts, and the marks that decide the tick.
pub fn describe(
    asked: &Asked,
    feed_url: &str,
    facts: &Facts,
    max_shorts: i64,
    now: DateTime<Utc>,
) -> Found {
    let dates: Vec<DateTime<Utc>> = facts
        .posts
        .iter()
        .filter_map(|(_, at)| *at)
        .filter(|at| plausible(*at, now))
        .collect();
    let latest = dates.iter().max().copied();
    let rate = per_day(&dates);
    let mut flags: Vec<String> = Vec::new();
    if rate.is_some_and(|r| r > max_shorts as f64) {
        flags.push("busy".into());
    }
    match latest {
        Some(at) if (now - at).num_days() > STALE_DAYS => flags.push("stale".into()),
        Some(_) => {}
        None => flags.push("undated".into()),
    }
    let checked = flags.is_empty();
    if is_mirror(feed_url, facts.site.as_deref()) {
        flags.push("mirror".into());
    }
    let title = [facts.title.as_str(), asked.name.as_str()]
        .into_iter()
        .find(|t| !t.trim().is_empty())
        .map(|t| clip(t.trim(), TITLE_MAX))
        .unwrap_or_else(|| domain(feed_url));
    Found {
        id: url_id(feed_url),
        title,
        url: asked.url.clone(),
        feed_url: feed_url.to_string(),
        latest_at: latest.map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true)),
        per_day: rate.map(|r| (r * 10_000.0).round() / 10_000.0),
        recent: facts
            .posts
            .iter()
            .map(|(t, _)| clip(t, TITLE_MAX))
            .filter(|t| !t.is_empty())
            .take(RECENT_TITLES)
            .collect(),
        reason: String::new(),
        flags,
        checked,
    }
}

/// Ids of what is already followed: each source's address and its feed.
pub fn followed(sources: &[Source]) -> HashSet<String> {
    sources
        .iter()
        .flat_map(|s| [Some(url_id(&s.url)), s.feed_url.as_deref().map(url_id)])
        .flatten()
        .collect()
}

/// Leaves out feeds that are already followed and keeps a feed once.
pub fn without_known(found: Vec<Found>, known: &HashSet<String>) -> Vec<Found> {
    let mut seen = HashSet::new();
    found
        .into_iter()
        .filter(|f| !known.contains(&f.id) && !known.contains(&url_id(&f.url)))
        .filter(|f| seen.insert(f.id.clone()))
        .collect()
}

/// The reason as one line. An answer too short to say anything ("x", "-", "n/a") counts as no reason, so the feed
/// is asked about again.
fn one_line(v: &Value, lang: &str) -> String {
    let reason: String = v
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if reason.chars().count() < REASON_MIN {
        return String::new();
    }
    clip(&reason, reason_max(lang))
}

/// Gives the feeds that still have no reason the ones in a second answer. The order stays.
pub fn fill_reasons(found: &mut [Found], value: &Value, lang: &str) {
    for v in value["feeds"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let reason = one_line(&v["reason"], lang);
        if let Some(f) = found
            .iter_mut()
            .find(|f| f.reason.is_empty() && v["id"].as_str() == Some(f.id.as_str()))
        {
            f.reason = reason;
        }
    }
}

/// Puts the model's reasons on the feeds and orders them its way. Ids it did not return keep their place after
/// the ones it did, without a reason; ids it made up are ignored.
pub fn apply_rank(found: Vec<Found>, value: &Value, lang: &str) -> Vec<Found> {
    let mut rest: Vec<Option<Found>> = found.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(rest.len());
    for v in value["feeds"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let Some(id) = v["id"].as_str() else { continue };
        let Some(slot) = rest
            .iter_mut()
            .find(|f| f.as_ref().is_some_and(|f| f.id == id))
        else {
            continue;
        };
        let mut f = slot.take().expect("slot holds a feed");
        f.reason = one_line(&v["reason"], lang);
        out.push(f);
    }
    out.extend(rest.into_iter().flatten());
    out
}

/// Reads every suggested address at once, a few at a time. What has not answered by the deadline counts as
/// unreachable. Results come back in the order the addresses were given.
fn check_all(
    asked: &[Asked],
    input: &Input,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Vec<Result<Found, Miss>> {
    let total = asked.len();
    let queue: Arc<Mutex<VecDeque<(usize, Asked)>>> =
        Arc::new(Mutex::new(asked.iter().cloned().enumerate().collect()));
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<(usize, Result<Found, Miss>)>();
    let (reach, max_shorts, at) = (input.reach, input.max_shorts, input.now);
    for _ in 0..CHECK_AT_ONCE.min(total) {
        let (queue, stop, tx) = (queue.clone(), stop.clone(), tx.clone());
        thread::spawn(move || {
            loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                let Some((n, a)) = next else { return };
                let result = fetch::find_feed(reach, &a.url)
                    .map(|(page, facts)| describe(&a, &page.url, &facts, max_shorts, at));
                if tx.send((n, result)).is_err() {
                    return;
                }
            }
        });
    }
    drop(tx);
    let mut results: Vec<Result<Found, Miss>> = vec![Err(Miss::Unreachable); total];
    let deadline = Instant::now() + CHECK_WITHIN;
    let mut done = 0;
    progress(0, total);
    while done < total {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok((n, r)) => {
                results[n] = r;
                done += 1;
                progress(done, total);
            }
            Err(_) => break,
        }
    }
    stop.store(true, Ordering::Relaxed);
    results
}

/// The whole search: ask, check, rank. `step` is told `ask`, `check` (with counts) and `rank` as it goes.
/// Fails only when the model gives no usable address or no address could be reached. A broken ranking answer
/// leaves the checked feeds in the order they were found, and a feed the model gave no reason for is asked about
/// once more; if it still has none the screen shows its latest post titles instead.
pub fn run(
    ask: Ask,
    input: &Input,
    step: &(dyn Fn(&str, usize, usize) + Sync),
) -> Result<Research, String> {
    step("ask", 0, 0);
    let already: Vec<Value> = input
        .sources
        .iter()
        .map(|s| json!({ "name": s.title, "url": s.url }))
        .collect();
    let question = json!({ "interests": input.interests, "language": language_name(input.lang), "already": already });
    let answer = ask(ask_prompt(input.lang), question, ask_schema()).map_err(|e| {
        eprintln!("find blogs, ask: {e}");
        "error.research_model".to_string()
    })?;
    let asked = parse_asked(&answer);
    if asked.is_empty() {
        return Err("error.research_model".into());
    }

    let checked = check_all(&asked, input, &|done, total| step("check", done, total));
    let unreachable = checked
        .iter()
        .filter(|r| matches!(r, Err(Miss::Unreachable)))
        .count();
    if unreachable == asked.len() {
        return Err("error.research_network".into());
    }
    let opened: Vec<Found> = checked.into_iter().flatten().collect();
    let mut found = without_known(opened, &followed(input.sources));
    let dropped = asked.len() - found.len();

    if !found.is_empty() {
        step("rank", 0, 0);
        let question = |feeds: &[&Found]| {
            let feeds: Vec<Value> = feeds
                .iter()
                .map(|f| json!({ "id": f.id, "title": f.title, "latest_posts": f.recent }))
                .collect();
            json!({ "interests": input.interests, "feeds": feeds })
        };
        let all: Vec<&Found> = found.iter().collect();
        match ask(rank_prompt(input.lang), question(&all), rank_schema()) {
            Ok(v) => found = apply_rank(found, &v, input.lang),
            Err(e) => eprintln!("find blogs, rank: {e}"),
        }
        // Feeds the answer left out or gave no reason are asked about once more, on their own.
        let left: Vec<&Found> = found
            .iter()
            .filter(|f| f.reason.is_empty() && !f.recent.is_empty())
            .collect();
        if !left.is_empty() {
            match ask(rank_prompt(input.lang), question(&left), rank_schema()) {
                Ok(v) => fill_reasons(&mut found, &v, input.lang),
                Err(e) => eprintln!("find blogs, reasons again: {e}"),
            }
        }
    }
    Ok(Research {
        interests: input.interests.to_string(),
        at: now(),
        status: "done".into(),
        error: None,
        dropped,
        candidates: found,
    })
}

/// The source a ticked feed becomes. It was read moments ago, so nothing is fetched again.
pub fn to_source(f: &Found) -> Source {
    Source {
        id: url_id(&f.url),
        url: f.url.clone(),
        kind: "blog".into(),
        feed_url: Some(f.feed_url.clone()),
        title: f.title.clone(),
        added_at: now(),
        checked_at: None,
        error: None,
        latest_at: f.latest_at.clone(),
    }
}

/// Moves the ticked feeds from the search result into `sources` and returns how many went in. An id that is not
/// in the result adds nothing, and a feed that is already followed is taken off the list without being added twice.
pub fn take_picked(
    research: &mut Research,
    ids: &HashSet<&str>,
    sources: &mut Vec<Source>,
) -> usize {
    let mut known = followed(sources);
    let mut added = 0;
    research.candidates.retain(|f| {
        if !ids.contains(f.id.as_str()) {
            return true;
        }
        let source = to_source(f);
        if !known.contains(&f.id) && !known.contains(&source.id) {
            known.extend([f.id.clone(), source.id.clone()]);
            sources.push(source);
            added += 1;
        }
        false
    });
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn day(y: i32, m: u32, d: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, 9, 0, 0).unwrap()
    }

    fn facts(title: &str, site: Option<&str>, posts: &[(&str, Option<DateTime<Utc>>)]) -> Facts {
        Facts {
            title: title.into(),
            site: site.map(String::from),
            posts: posts.iter().map(|(t, d)| (t.to_string(), *d)).collect(),
        }
    }

    fn asked(url: &str) -> Asked {
        Asked {
            name: "Named".into(),
            url: url.into(),
        }
    }

    #[test]
    fn reads_only_real_addresses_from_the_model_once() {
        let v = json!({ "sources": [
            { "name": " A ", "url": "https://a.dev/blog", "about": "x", "fits": "y" },
            { "name": "A again", "url": "https://a.dev/blog/", "about": "", "fits": "" },
            { "name": "No scheme", "url": "b.dev", "about": "", "fits": "" },
            { "name": "File", "url": "file:///etc/passwd", "about": "", "fits": "" },
            { "name": "Script", "url": "javascript:alert(1)", "about": "", "fits": "" },
            { "url": 3 },
            "https://c.dev/feed.xml",
            { "name": "D", "url": " http://d.dev " }
        ] });
        let got = parse_asked(&v);
        assert_eq!(
            got.iter().map(|a| a.url.as_str()).collect::<Vec<_>>(),
            [
                "https://a.dev/blog",
                "https://c.dev/feed.xml",
                "http://d.dev/"
            ]
        );
        assert_eq!(got[0].name, "A");
        assert!(parse_asked(&json!({ "sources": "none" })).is_empty());
        assert!(parse_asked(&json!(null)).is_empty());
        let many: Vec<Value> = (0..80)
            .map(|n| json!({ "url": format!("https://s{n}.dev") }))
            .collect();
        assert_eq!(parse_asked(&json!({ "sources": many })).len(), READ_AT_MOST);
    }

    #[test]
    fn counts_posts_a_day_over_the_span_of_the_feed() {
        assert_eq!(per_day(&[]), None);
        assert_eq!(per_day(&[day(2026, 12, 1)]), None);
        let same_day: Vec<_> = (0..492).map(|_| day(2026, 12, 22)).collect();
        assert_eq!(per_day(&same_day), Some(492.0));
        let ten_over_ninety: Vec<_> = (0..10)
            .map(|n| day(2026, 12, 20) - chrono::Duration::days(n * 10))
            .collect();
        let rate = per_day(&ten_over_ninety).unwrap();
        assert!((rate - 10.0 / 90.0).abs() < 1e-9);
    }

    #[test]
    fn ticks_a_feed_that_posted_lately_and_not_too_often() {
        let now = day(2026, 12, 23);
        let f = describe(
            &asked("https://a.dev"),
            "https://a.dev/feed.xml",
            &facts(
                "A blog",
                Some("https://a.dev/"),
                &[
                    ("Newest", Some(day(2026, 12, 20))),
                    ("Older", Some(day(2026, 11, 20))),
                    ("", Some(day(2026, 10, 20))),
                ],
            ),
            10,
            now,
        );
        assert!(f.checked && f.flags.is_empty());
        assert_eq!(f.title, "A blog");
        assert_eq!(f.recent, ["Newest", "Older"]);
        assert_eq!(f.latest_at.as_deref(), Some("2026-12-20T09:00:00Z"));
        assert_eq!(f.id, url_id("https://a.dev/feed.xml"));
    }

    #[test]
    fn unticks_busy_resting_and_undated_feeds_and_says_why() {
        let now = day(2026, 12, 23);
        let a = asked("https://a.dev");
        let busy: Vec<(&str, Option<DateTime<Utc>>)> = (0..27)
            .map(|_| ("paper", Some(day(2026, 12, 22))))
            .collect();
        let f = describe(&a, "https://a.dev/rss", &facts("", None, &busy), 10, now);
        assert_eq!(
            (f.checked, f.flags.as_slice()),
            (false, &["busy".to_string()][..])
        );
        assert_eq!(f.title, "Named");
        // The same feed is fine for someone who makes 30 shorts at a time.
        assert!(describe(&a, "https://a.dev/rss", &facts("", None, &busy), 30, now).checked);

        let old = [
            ("Last post", Some(day(2025, 11, 1))),
            ("Before", Some(day(2025, 6, 1))),
        ];
        let f = describe(&a, "https://a.dev/rss", &facts("Old", None, &old), 10, now);
        assert_eq!(
            (f.checked, f.flags.as_slice()),
            (false, &["stale".to_string()][..])
        );

        let at_the_edge = [("Edge", Some(now - chrono::Duration::days(STALE_DAYS)))];
        assert!(
            describe(
                &a,
                "https://a.dev/rss",
                &facts("", None, &at_the_edge),
                10,
                now
            )
            .checked
        );

        let undated = [("No date", None)];
        let f = describe(&a, "https://a.dev/rss", &facts("", None, &undated), 10, now);
        assert_eq!(
            (f.checked, f.flags.as_slice()),
            (false, &["undated".to_string()][..])
        );
        assert_eq!(f.per_day, None);
    }

    #[test]
    fn dates_no_post_can_have_do_not_stretch_the_feed() {
        let now = day(2026, 12, 23);
        // Pages without a date come as year 1 or 1970; one post is dated years ahead by mistake.
        let posts = [
            ("Newest", Some(day(2026, 12, 3))),
            ("Older", Some(day(2026, 8, 25))),
            ("About", Utc.with_ymd_and_hms(1, 1, 1, 0, 0, 0).single()),
            (
                "Archive",
                Utc.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).single(),
            ),
            ("Typo", Some(day(2062, 1, 1))),
        ];
        let f = describe(
            &asked("https://a.dev"),
            "https://a.dev/index.xml",
            &facts("A", None, &posts),
            10,
            now,
        );
        assert_eq!(f.latest_at.as_deref(), Some("2026-12-03T09:00:00Z"));
        assert!((f.per_day.unwrap() - 0.02).abs() < 1e-9, "{:?}", f.per_day);
        assert!(f.checked);
        // One dated post: the latest date is known, the rate is not.
        let one = [
            ("Only", Some(day(2026, 12, 3))),
            ("About", Utc.with_ymd_and_hms(1, 1, 1, 0, 0, 0).single()),
        ];
        let f = describe(
            &asked("https://a.dev"),
            "https://a.dev/index.xml",
            &facts("A", None, &one),
            10,
            now,
        );
        assert_eq!(
            (f.latest_at.is_some(), f.per_day, f.checked),
            (true, None, true)
        );
    }

    #[test]
    fn marks_a_feed_served_for_someone_elses_site() {
        assert!(is_mirror("https://rsshub.app/some/blog", None));
        assert!(is_mirror(
            "https://raw.githubusercontent.com/someone/feeds/main/lab.xml",
            Some("https://www.lab.example/engineering")
        ));
        assert!(is_mirror(
            "https://someone.github.io/feeds/lab.xml",
            Some("https://lab.example/")
        ));
        assert!(!is_mirror(
            "https://blog.lab.example/feed",
            Some("https://www.lab.example/")
        ));
        assert!(!is_mirror(
            "https://someone.github.io/atom.xml",
            Some("https://someone.github.io/")
        ));
        assert!(!is_mirror(
            "https://feeds.feedburner.com/lab",
            Some("https://lab.example/")
        ));
        assert!(!is_mirror(
            "https://lab.co.kr/rss",
            Some("https://blog.lab.co.kr/")
        ));
        assert!(is_mirror(
            "https://other.co.kr/rss",
            Some("https://lab.co.kr/")
        ));
        assert!(!is_mirror("https://a.dev/feed", None));
        // A mirror stays ticked: the mark is shown, the choice is the person's.
        let f = describe(
            &asked("https://rsshub.app/lab/blog"),
            "https://rsshub.app/lab/blog",
            &facts(
                "Lab",
                Some("https://lab.example"),
                &[("Post", Some(day(2026, 12, 20)))],
            ),
            10,
            day(2026, 12, 23),
        );
        assert_eq!(
            (f.checked, f.flags.as_slice()),
            (true, &["mirror".to_string()][..])
        );
    }

    fn found(feed: &str, site: &str) -> Found {
        Found {
            id: url_id(feed),
            url: site.into(),
            feed_url: feed.into(),
            title: feed.into(),
            checked: true,
            ..Default::default()
        }
    }

    fn source(url: &str, feed: Option<&str>) -> Source {
        Source {
            id: url_id(url),
            url: url.into(),
            kind: "blog".into(),
            feed_url: feed.map(String::from),
            title: String::new(),
            added_at: now(),
            checked_at: None,
            error: None,
            latest_at: None,
        }
    }

    #[test]
    fn leaves_out_what_is_already_followed_and_repeats() {
        let known = followed(&[
            source("https://a.dev", Some("https://a.dev/feed.xml")),
            source("https://b.dev/post/one", None),
        ]);
        let got = without_known(
            vec![
                found("https://a.dev/feed.xml", "https://a.dev/blog"),
                found("https://b.dev/rss", "https://b.dev/post/one/"),
                found("https://c.dev/rss", "https://c.dev"),
                found("https://c.dev/rss/", "https://www.c.dev"),
                found("https://d.dev/atom.xml", "https://d.dev"),
            ],
            &known,
        );
        assert_eq!(
            got.iter().map(|f| f.feed_url.as_str()).collect::<Vec<_>>(),
            ["https://c.dev/rss", "https://d.dev/atom.xml"]
        );
    }

    #[test]
    fn orders_by_the_models_answer_and_survives_a_broken_one() {
        let list = || {
            vec![
                found("https://a.dev/f", "https://a.dev"),
                found("https://b.dev/f", "https://b.dev"),
                found("https://c.dev/f", "https://c.dev"),
            ]
        };
        let (a, b, c) = (
            url_id("https://a.dev/f"),
            url_id("https://b.dev/f"),
            url_id("https://c.dev/f"),
        );
        let v = json!({ "feeds": [
            { "id": c, "reason": "  agents\n and   evals " },
            { "id": "made-up", "reason": "ignored" },
            { "id": a, "reason": "" },
            { "id": c, "reason": "second time is ignored" },
            { "reason": "no id" }
        ] });
        let got = apply_rank(list(), &v, "en");
        assert_eq!(
            got.iter().map(|f| f.id.clone()).collect::<Vec<_>>(),
            [c.clone(), a.clone(), b.clone()]
        );
        assert_eq!(got[0].reason, "agents and evals");
        assert!(got[1].reason.is_empty() && got[2].reason.is_empty());
        for broken in [json!(null), json!({ "feeds": "x" }), json!([1, 2])] {
            let got = apply_rank(list(), &broken, "en");
            assert_eq!(
                got.iter().map(|f| f.id.clone()).collect::<Vec<_>>(),
                [a.clone(), b.clone(), c.clone()]
            );
        }
        // A reason too short to say anything is no reason; a short one in Korean is.
        for junk in ["x", "-", "n/a", "  ?  ", ""] {
            assert_eq!(one_line(&json!(junk), "en"), "", "{junk:?}");
        }
        assert_eq!(
            one_line(&json!("에이전트 개발 글"), "ko"),
            "에이전트 개발 글"
        );
        let long = "가".repeat(300);
        let got = apply_rank(
            list(),
            &json!({ "feeds": [{ "id": a, "reason": long }] }),
            "ko",
        );
        assert!(got[0].reason.chars().count() <= reason_max("ko"));
    }

    #[test]
    fn only_ticked_feeds_from_the_result_become_sources() {
        let mut research = Research {
            status: "done".into(),
            candidates: vec![
                found("https://a.dev/f", "https://a.dev"),
                found("https://b.dev/f", "https://b.dev/f"),
                found("https://c.dev/f", "https://c.dev"),
                found("https://d.dev/f", "https://d.dev"),
            ],
            ..Default::default()
        };
        let mut sources = vec![source("https://d.dev", Some("https://d.dev/f"))];
        let (a, b, d) = (
            url_id("https://a.dev/f"),
            url_id("https://b.dev/f"),
            url_id("https://d.dev/f"),
        );
        let ids: HashSet<&str> = [a.as_str(), b.as_str(), d.as_str(), "0123456789abcdef"].into();
        assert_eq!(take_picked(&mut research, &ids, &mut sources), 2);
        assert_eq!(
            sources
                .iter()
                .map(|s| (s.url.as_str(), s.kind.as_str(), s.feed_url.as_deref()))
                .collect::<Vec<_>>(),
            [
                ("https://d.dev", "blog", Some("https://d.dev/f")),
                ("https://a.dev", "blog", Some("https://a.dev/f")),
                ("https://b.dev/f", "blog", Some("https://b.dev/f")),
            ]
        );
        assert_eq!(
            research
                .candidates
                .iter()
                .map(|f| f.url.as_str())
                .collect::<Vec<_>>(),
            ["https://c.dev"]
        );
        assert_eq!(take_picked(&mut research, &HashSet::new(), &mut sources), 0);
        assert_eq!((research.candidates.len(), sources.len()), (1, 3));
    }

    /// A site on this machine: `routes` maps a path to (content type, body).
    fn serve(routes: Vec<(&'static str, &'static str, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
                let mut stream = stream;
                let reply = match routes.iter().find(|(p, _, _)| *p == path) {
                    Some((_, ty, body)) => format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: {ty}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    ),
                    None => {
                        "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                            .to_string()
                    }
                };
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        base
    }

    fn rss(title: &str, posts: &[(&str, DateTime<Utc>)]) -> String {
        let items: String = posts
            .iter()
            .enumerate()
            .map(|(n, (t, d))| {
                format!(
                    "<item><title>{t}</title><link>/p{n}</link><pubDate>{}</pubDate></item>",
                    d.to_rfc2822()
                )
            })
            .collect();
        format!(
            r#"<?xml version="1.0"?><rss version="2.0"><channel><title>{title}</title>{items}</channel></rss>"#
        )
    }

    #[test]
    fn a_search_keeps_only_feeds_that_open_and_finishes_without_a_ranking() {
        let now = Utc::now();
        let ago = |days: i64| now - chrono::Duration::days(days);
        let linked = serve(vec![
            ("/", "text/html", r#"<html><head><title>Linked</title><link rel="alternate" type="application/rss+xml" href="/posts.rss"></head><body></body></html>"#.into()),
            ("/posts.rss", "application/rss+xml", rss("Linked blog", &[("Agents in production", ago(2)), ("Evals that hold", ago(30))])),
        ]);
        let guessed = serve(vec![
            (
                "/blog",
                "text/html",
                "<html><head><title>Guessed</title></head><body></body></html>".into(),
            ),
            (
                "/blog/feed.xml",
                "text/xml",
                rss(
                    "Guessed blog",
                    &[("Old news", ago(400)), ("Older news", ago(500))],
                ),
            ),
        ]);
        let many: Vec<(&str, DateTime<Utc>)> = (0..40).map(|_| ("Paper", ago(1))).collect();
        let papers = serve(vec![("/rss", "application/rss+xml", rss("Papers", &many))]);
        let no_feed = serve(vec![(
            "/",
            "text/html",
            "<html><title>No feed here</title></html>".into(),
        )]);
        let empty = serve(vec![("/feed", "application/rss+xml", rss("Empty", &[]))]);
        let followed_blog = serve(vec![(
            "/feed",
            "application/rss+xml",
            rss("Followed", &[("Seen", ago(3))]),
        )]);

        let answers = Mutex::new(vec![
            Err("the second try was cut off too".to_string()),
            Err("ranking answer was cut off".to_string()),
            Ok(json!({ "sources": [
                { "name": "Linked", "url": format!("{linked}/") },
                { "name": "Guessed", "url": format!("{guessed}/blog") },
                { "name": "Papers", "url": format!("{papers}/rss") },
                { "name": "No feed", "url": format!("{no_feed}/") },
                { "name": "Empty", "url": format!("{empty}/feed") },
                { "name": "Followed", "url": format!("{followed_blog}/feed") },
                { "name": "Gone", "url": "http://127.0.0.1:9/" },
                { "name": "Not an address", "url": "ftp://x" }
            ] })),
        ]);
        let asked_with = Mutex::new(Vec::new());
        let ask = |system: String, question: Value, _schema: Value| {
            asked_with.lock().unwrap().push((system, question));
            answers.lock().unwrap().pop().unwrap()
        };
        let steps = Mutex::new(Vec::new());
        let sources = [source(
            &format!("{followed_blog}/feed"),
            Some(&format!("{followed_blog}/feed")),
        )];
        let input = Input {
            interests: "AI agents",
            lang: "ko",
            max_shorts: 10,
            sources: &sources,
            reach: Reach::Local,
            now,
        };
        let got = run(&ask, &input, &|s, done, total| {
            steps.lock().unwrap().push((s.to_string(), done, total))
        })
        .unwrap();

        assert_eq!(got.status, "done");
        assert_eq!(got.interests, "AI agents");
        let by_title = |t: &str| got.candidates.iter().find(|f| f.title == t).unwrap();
        assert_eq!(got.candidates.len(), 3);
        assert_eq!(got.dropped, 4);
        let l = by_title("Linked blog");
        assert!(l.checked && l.feed_url.ends_with("/posts.rss") && l.reason.is_empty());
        assert_eq!(l.recent, ["Agents in production", "Evals that hold"]);
        assert_eq!(by_title("Guessed blog").flags, ["stale"]);
        assert!(
            by_title("Guessed blog")
                .feed_url
                .ends_with("/blog/feed.xml")
        );
        assert_eq!(by_title("Papers").flags, ["busy"]);
        assert!(!by_title("Papers").checked);

        let steps = steps.into_inner().unwrap();
        assert_eq!(steps.first().unwrap().0, "ask");
        assert!(steps.contains(&("check".into(), 7, 7)));
        assert_eq!(steps.last().unwrap().0, "rank");
        let asked_with = asked_with.into_inner().unwrap();
        assert!(asked_with[0].0.contains("Korean"));
        assert_eq!(
            asked_with[0].1["already"][0]["url"],
            format!("{followed_blog}/feed")
        );
        // The ranking failed, so every feed is asked about once more and no further.
        assert_eq!(asked_with.len(), 3);
        assert_eq!(asked_with[2].1["feeds"].as_array().unwrap().len(), 3);
        // The ranking question carries post titles and nothing the first answer claimed.
        let feeds = asked_with[1].1["feeds"].as_array().unwrap();
        assert_eq!(feeds.len(), 3);
        assert!(feeds.iter().all(|f| {
            f.as_object()
                .unwrap()
                .keys()
                .all(|k| ["id", "title", "latest_posts"].contains(&k.as_str()))
        }));
    }

    #[test]
    fn feeds_left_without_a_reason_are_asked_about_once_more() {
        let now = Utc::now();
        let ago = |days: i64| now - chrono::Duration::days(days);
        let site = |title: &'static str, post: &'static str| {
            serve(vec![(
                "/feed",
                "application/rss+xml",
                rss(title, &[(post, ago(3))]),
            )])
        };
        let (a, b, c) = (
            site("A", "Agents"),
            site("B", "Cooking"),
            site("C", "Gardening"),
        );
        let id = |base: &str| url_id(&format!("{base}/feed"));
        let (ia, ib, ic) = (id(&a), id(&b), id(&c));
        let calls = Mutex::new(Vec::new());
        let ask = |_: String, question: Value, _: Value| {
            let mut calls = calls.lock().unwrap();
            calls.push(question);
            Ok(match calls.len() {
                1 => json!({ "sources": [
                    { "url": format!("{a}/feed") }, { "url": format!("{b}/feed") }, { "url": format!("{c}/feed") }
                ] }),
                // C comes first, B has a reason that says nothing and A is left out.
                2 => {
                    json!({ "feeds": [{ "id": ic, "reason": "gardening" }, { "id": ib, "reason": "x" }] })
                }
                // The second answer names A, says nothing useful about B and tries to rewrite C.
                _ => {
                    json!({ "feeds": [{ "id": ia, "reason": "agent posts" }, { "id": ic, "reason": "rewritten" }] })
                }
            })
        };
        let input = Input {
            interests: "agents",
            lang: "en",
            max_shorts: 10,
            sources: &[],
            reach: Reach::Local,
            now,
        };
        let got = run(&ask, &input, &|_, _, _| {}).unwrap();
        let reasons: Vec<(&str, &str)> = got
            .candidates
            .iter()
            .map(|f| (f.title.as_str(), f.reason.as_str()))
            .collect();
        assert_eq!(
            reasons,
            [("C", "gardening"), ("B", ""), ("A", "agent posts")]
        );
        let calls = calls.into_inner().unwrap();
        assert_eq!(calls.len(), 3);
        let again: Vec<&str> = calls[2]["feeds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["title"].as_str().unwrap())
            .collect();
        assert_eq!(again, ["B", "A"]);
        // Every feed has a reason after the first answer: nothing more is asked.
        let calls = Mutex::new(0);
        let ask = |_: String, _: Value, _: Value| {
            let mut n = calls.lock().unwrap();
            *n += 1;
            Ok(if *n == 1 {
                json!({ "sources": [{ "url": format!("{a}/feed") }] })
            } else {
                json!({ "feeds": [{ "id": ia, "reason": "agent posts" }] })
            })
        };
        assert_eq!(
            run(&ask, &input, &|_, _, _| {}).unwrap().candidates[0].reason,
            "agent posts"
        );
        assert_eq!(calls.into_inner().unwrap(), 2);
    }

    #[test]
    fn a_search_fails_when_the_model_or_the_network_gives_nothing() {
        let input = Input {
            interests: "x",
            lang: "en",
            max_shorts: 10,
            sources: &[],
            reach: Reach::Local,
            now: Utc::now(),
        };
        let quiet = |_: &str, _: usize, _: usize| {};
        let no_model = |_: String, _: Value, _: Value| Err("no model".to_string());
        assert_eq!(
            run(&no_model, &input, &quiet).unwrap_err(),
            "error.research_model"
        );
        let nothing = |_: String, _: Value, _: Value| Ok(json!({ "sources": [{ "url": "nope" }] }));
        assert_eq!(
            run(&nothing, &input, &quiet).unwrap_err(),
            "error.research_model"
        );
        let dead = |_: String, _: Value, _: Value| {
            Ok(
                json!({ "sources": [{ "url": "http://127.0.0.1:9/" }, { "url": "http://127.0.0.1:9/b" }] }),
            )
        };
        assert_eq!(
            run(&dead, &input, &quiet).unwrap_err(),
            "error.research_network"
        );
        // Pages that open but have no feed are not a network failure: the search ends with nothing found.
        let plain = serve(vec![("/", "text/html", "<html></html>".into())]);
        let feedless = move |_: String, _: Value, _: Value| {
            Ok(json!({ "sources": [{ "url": format!("{plain}/") }] }))
        };
        let got = run(&feedless, &input, &quiet).unwrap();
        assert_eq!((got.candidates.len(), got.dropped), (0, 1));
    }

    #[test]
    fn a_suggested_address_cannot_reach_this_machine_or_the_local_network() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.0.10",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
        ] {
            assert!(!fetch::is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["93.184.216.34", "8.8.8.8", "2606:4700:4700::1111"] {
            assert!(fetch::is_public(ip.parse().unwrap()), "{ip}");
        }
        let site = serve(vec![(
            "/feed",
            "application/rss+xml",
            rss("Local", &[("Post", Utc::now())]),
        )]);
        assert!(fetch::find_feed(Reach::Local, &format!("{site}/feed")).is_ok());
        for url in [
            format!("{site}/feed"),
            "http://localhost/feed".into(),
            "http://[::1]/feed".into(),
            "http://169.254.169.254/latest/meta-data".into(),
            "file:///etc/hosts".into(),
        ] {
            assert_eq!(
                fetch::find_feed(Reach::Public, &url).err(),
                Some(Miss::Unreachable),
                "{url}"
            );
        }
    }
}
