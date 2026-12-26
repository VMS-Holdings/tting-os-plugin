//! Channel Talk Open API v5. The chat list has no date filter and its order is not documented, so one read goes over
//! all open chats, asks for those that left the open lists, then goes back through the closed ones.
use crate::link::{Ask, Page, Person, Said};
use crate::net::{Body, Fail, Http, Req, json};
use crate::util::stamp;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const BASE: &str = "https://api.channel.io/open/v5";
/// Calls one `pull` makes before it hands over what it has. The API refills 10 a second.
const CALLS: usize = 30;
const PAGE: usize = 100;
/// Messages read of one chat: the newest, and the first few when there are more.
const RECENT: usize = 200;
const FIRST: usize = 20;
const GONE: &str = "gone";
const STEPS: [&str; 5] = ["opened", "queued", "snoozed", GONE, "closed"];

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;
/// For clocks that differ and changes that show up late.
const OVERLAP: i64 = 10 * MINUTE;
/// How far back the daily look through the closed list goes.
const SWEEP: i64 = 30 * DAY;

/// Times are Unix milliseconds, as in the API.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Cursor {
    /// When the last finished read began.
    since: i64,
    swept: i64,
    /// When the read under way began; 0 between reads.
    began: i64,
    step: usize,
    next: Option<String>,
    /// Update time of each chat when it was last read.
    have: BTreeMap<String, i64>,
    /// Open chats the read under way has met.
    seen: BTreeSet<String>,
}

struct Api<'a> {
    http: &'a dyn Http,
    key: &'a str,
    secret: &'a str,
    calls: usize,
}

impl Api<'_> {
    fn sign(&self, r: Req) -> Req {
        r.header("x-access-key", self.key.trim())
            .header("x-access-secret", self.secret.trim())
            .header("Accept", "application/json")
    }

    fn get(&mut self, path: &str) -> Result<Value, Fail> {
        self.calls += 1;
        json(
            self.http
                .send(self.sign(Req::get(format!("{BASE}{path}"))))?,
        )
    }

    fn spent(&self) -> bool {
        self.calls >= CALLS
    }

    fn messages(&mut self, id: &str, order: &str, limit: usize) -> Result<Vec<Value>, Fail> {
        let path = format!(
            "/user-chats/{}/messages?sortOrder={order}&limit={limit}",
            enc(id)
        );
        Ok(self.get(&path)?["messages"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    /// `None`: nobody has written yet, or the chat is listed but its messages are not there.
    fn ask(&mut self, chat: &Value, user: &Value) -> Result<Option<Ask>, Fail> {
        let id = text(&chat["id"]);
        let mut list = match self.messages(&id, "desc", RECENT) {
            Err(Fail::Gone) => return Ok(None),
            r => r?,
        };
        if list.len() >= RECENT {
            for m in self.messages(&id, "asc", FIRST)? {
                if !list.iter().any(|x| x["id"] == m["id"]) {
                    list.push(m);
                }
            }
        }
        list.sort_by_key(|m| ms(&m["createdAt"]));
        let messages: Vec<Said> = list.iter().filter_map(said).collect();
        if messages.is_empty() {
            return Ok(None);
        }
        Ok(Some(Ask {
            who: person(chat, user),
            url: format!(
                "https://desk.channel.io/#/channels/{}/user_chats/{id}",
                text(&chat["channelId"])
            ),
            closed: chat["state"] == "closed",
            ext_id: id,
            messages,
            ..Default::default()
        }))
    }
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn first(of: &[&Value]) -> String {
    of.iter()
        .map(|v| text(v))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn ms(v: &Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_f64().map(|n| n as i64))
        .unwrap_or(0)
}

/// The newest of the times that move when something happens in a chat.
fn updated(chat: &Value) -> i64 {
    [
        "updatedAt",
        "frontUpdatedAt",
        "deskUpdatedAt",
        "closedAt",
        "openedAt",
        "createdAt",
    ]
    .iter()
    .map(|k| ms(&chat[*k]))
    .max()
    .unwrap_or(0)
}

fn person(chat: &Value, user: &Value) -> Person {
    let p = &user["profile"];
    Person {
        ext_id: first(&[&user["id"], &chat["userId"]]),
        name: first(&[&user["name"], &p["name"]]),
        tel: first(&[
            &p["mobileNumber"],
            &user["mobileNumber"],
            &user["landlineNumber"],
        ]),
        email: first(&[&p["email"], &user["email"]]),
    }
}

/// `None` for what the customer does not see or nobody wrote: notes of the team, bots, events, deleted messages.
fn said(m: &Value) -> Option<Said> {
    let has = |o: &str| {
        m["options"]
            .as_array()
            .is_some_and(|l| l.iter().any(|x| x == o))
    };
    let me = match m["personType"].as_str()? {
        "user" => false,
        "manager" => true,
        // What `reply` sends is stored as a bot's message.
        "bot" if has("actAsManager") => true,
        _ => return None,
    };
    let file = m["files"].as_array().is_some_and(|f| !f.is_empty());
    let words = text(&m["plainText"]);
    if has("private") || m["log"].is_object() || m["state"] == "removed" {
        return None;
    }
    if words.is_empty() && !file {
        return None;
    }
    Some(Said {
        ext_id: text(&m["id"]),
        at: DateTime::from_timestamp_millis(ms(&m["createdAt"]))
            .map(stamp)
            .unwrap_or_default(),
        me,
        text: words,
        file,
    })
}

/// The account name, when the keys work.
pub fn check(http: &dyn Http, key: &str, secret: &str) -> Result<String, Fail> {
    let mut api = Api {
        http,
        key,
        secret,
        calls: 0,
    };
    Ok(text(&api.get("/channel")?["channel"]["name"]))
}

/// Goes on with the read in `c`. `false`: the calls of this `pull` are spent.
fn walk(api: &mut Api, c: &mut Cursor, asks: &mut Vec<Ask>) -> Result<bool, Fail> {
    let sweep = c.began - c.swept >= DAY;
    while let Some(&state) = STEPS.get(c.step) {
        if state == GONE {
            let gone: Vec<String> = c
                .have
                .keys()
                .filter(|id| !c.seen.contains(*id))
                .cloned()
                .collect();
            for id in gone {
                if api.spent() {
                    return Ok(false);
                }
                match api.get(&format!("/user-chats/{}", enc(&id))) {
                    Ok(v) => {
                        let chat = &v["userChat"];
                        asks.extend(api.ask(chat, &v["user"])?);
                        if chat["state"] != "closed" {
                            c.have.insert(id.clone(), updated(chat));
                            c.seen.insert(id);
                            continue;
                        }
                    }
                    Err(Fail::Gone) => asks.push(Ask {
                        ext_id: id.clone(),
                        closed: true,
                        ..Default::default()
                    }),
                    Err(e) => return Err(e),
                }
                c.have.remove(&id);
            }
            c.step += 1;
            continue;
        }

        if api.spent() {
            return Ok(false);
        }
        let mut path = format!("/user-chats?state={state}&sortOrder=desc&limit={PAGE}");
        if let Some(n) = &c.next {
            path.push_str(&format!("&since={}", enc(n)));
        }
        let v = api.get(&path)?;
        let none = vec![];
        let chats = v["userChats"].as_array().unwrap_or(&none);
        let users = v["users"].as_array().unwrap_or(&none);
        let closed = state == "closed";
        let from = if closed && sweep { c.swept } else { c.since } - OVERLAP;
        let floor = if sweep {
            from.min(c.began - SWEEP)
        } else {
            from
        };
        let mut old = true;
        for chat in chats {
            let (id, at) = (text(&chat["id"]), updated(chat));
            old &= at < floor;
            if !closed {
                c.seen.insert(id.clone());
            }
            // A chat waiting for an answer comes in whatever its age.
            let wanted = matches!(state, "opened" | "queued") || at >= from;
            if !wanted || c.have.get(&id) == Some(&at) {
                continue;
            }
            if api.spent() {
                return Ok(false);
            }
            let user = users.iter().find(|u| u["id"] == chat["userId"]);
            asks.extend(api.ask(chat, user.unwrap_or(&Value::Null))?);
            c.have.insert(id, at);
        }
        // The same place again is the end, whatever `next` says.
        let next = v["next"]
            .as_str()
            .filter(|n| {
                !n.is_empty()
                    && !chats.is_empty()
                    && !(closed && old)
                    && c.next.as_deref() != Some(*n)
            })
            .map(String::from);
        if next.is_none() {
            c.step += 1;
        }
        c.next = next;
    }
    let mut have = std::mem::take(&mut c.have);
    have.retain(|id, _| c.seen.contains(id));
    *c = Cursor {
        since: c.began,
        swept: if sweep { c.began } else { c.swept },
        have,
        ..Default::default()
    };
    Ok(true)
}

/// Conversations changed since the cursor (`Null`: the last 7 days, and every chat still open).
/// A chat deleted in Channel Talk comes closed and without messages.
pub fn pull(http: &dyn Http, key: &str, secret: &str, cursor: &Value) -> Result<Page, Fail> {
    let mut c: Cursor = serde_json::from_value(cursor.clone()).unwrap_or_default();
    let now = Utc::now().timestamp_millis();
    if c.since == 0 {
        c.since = now - 7 * DAY;
        c.swept = now;
    }
    if c.began == 0 {
        c.began = now;
    }
    let before = c.clone();
    let mut api = Api {
        http,
        key,
        secret,
        calls: 0,
    };
    let mut asks = vec![];
    let more = match walk(&mut api, &mut c, &mut asks) {
        Ok(done) => !done,
        Err(e) if asks.is_empty() && c == before => return Err(e),
        // What came before the failure is kept; the next call meets the failure again if it lasts.
        Err(_) => true,
    };
    Ok(Page {
        asks,
        cursor: json!(c),
        more,
    })
}

/// Text blocks are markup: `&`, `<` and `>` have to be written as entities.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Sends a reply. The answer is the service's key of the message, empty when it was sent but the key was not told.
/// `name` is shown to the customer as the sender; without one it is `Said("name")`.
pub fn reply(
    http: &dyn Http,
    key: &str,
    secret: &str,
    name: &str,
    ext_id: &str,
    text: &str,
) -> Result<String, Fail> {
    if name.trim().is_empty() {
        return Err(Fail::Said("name".into()));
    }
    let api = Api {
        http,
        key,
        secret,
        calls: 0,
    };
    let blocks: Vec<Value> = text
        .trim()
        .lines()
        .map(|l| match l.trim_end() {
            "" => json!({ "type": "text", "value": " " }),
            l => json!({ "type": "text", "value": escape(l) }),
        })
        .collect();
    let url = format!(
        "{BASE}/user-chats/{}/messages?botName={}",
        enc(ext_id),
        enc(name.trim())
    );
    // A person wrote it, so the chat counts as answered.
    let body = json!({ "blocks": blocks, "options": ["actAsManager"] });
    let r = http.send(api.sign(Req::post(url, Body::Json(body))))?;
    let v: Value = serde_json::from_slice(&r.body).unwrap_or_default();
    match r.status {
        200..=299 => Ok(self::text(&v["message"]["id"])),
        400 | 422 => match first(&[&v["errors"][0]["message"], &v["message"]]) {
            s if s.is_empty() => Err(Fail::Http(r.status)),
            s => Err(Fail::Said(s)),
        },
        _ => json(r).map(|_| String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{Mock, Resp, ok};
    use std::sync::Mutex;

    fn status(status: u16) -> Resp {
        Resp {
            status,
            ..Default::default()
        }
    }

    fn chat(id: &str, state: &str, at: i64) -> Value {
        json!({ "id": id, "channelId": "7", "userId": format!("u-{id}"), "state": state,
            "createdAt": at - MINUTE, "updatedAt": at })
    }

    fn msg(id: &str, who: &str, at: i64, words: &str) -> Value {
        json!({ "id": id, "personType": who, "personId": "1", "createdAt": at, "plainText": words })
    }

    /// Chats of a channel, answered like the API does. Every chat has one message of its customer.
    fn desk(chats: &[Value], r: &Req) -> Resp {
        let u = url::Url::parse(&r.url).unwrap();
        let q = |k: &str| {
            u.query_pairs()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.into_owned())
        };
        let path = u.path().trim_start_matches("/open/v5/user-chats");
        if path.is_empty() {
            let of: Vec<&Value> = chats
                .iter()
                .filter(|c| c["state"] == q("state").unwrap().as_str())
                .collect();
            let start: usize = q("since").map_or(0, |s| s.parse().unwrap());
            let page: Vec<&Value> = of.iter().skip(start).take(PAGE).copied().collect();
            let end = start + page.len();
            let next = if end < of.len() {
                json!(end.to_string())
            } else {
                Value::Null
            };
            let users: Vec<Value> = page
                .iter()
                .map(|c| json!({ "id": c["userId"], "name": "김하늘", "profile": { "mobileNumber": "+821000000000", "email": "buyer@example.com" } }))
                .collect();
            return ok(json!({ "userChats": page, "users": users, "next": next }));
        }
        let id = path.trim_start_matches('/').split('/').next().unwrap();
        let Some(c) = chats.iter().find(|c| c["id"] == id) else {
            return status(404);
        };
        if path.ends_with("/messages") {
            let at = updated(c);
            ok(json!({ "messages": [msg(&format!("m-{id}"), "user", at, "언제 와요?")] }))
        } else {
            ok(json!({ "userChat": c, "user": { "id": c["userId"], "name": "김하늘" } }))
        }
    }

    #[test]
    fn check_reads_the_channel_name() {
        let http = Mock::new(|r: &Req| {
            let has = |k: &str, v: &str| r.headers.iter().any(|(n, w)| n == k && w == v);
            assert!(has("x-access-key", "k") && has("x-access-secret", "s"));
            ok(json!({ "channel": { "id": "7", "name": "하늘상점" } }))
        });
        assert_eq!(check(&http, "k", "s").as_deref(), Ok("하늘상점"));
        let http = Mock::new(|_: &Req| status(401));
        assert_eq!(check(&http, "k", "s"), Err(Fail::Auth));
    }

    #[test]
    fn keeps_only_what_the_customer_sees() {
        let now = Utc::now().timestamp_millis();
        let with = |mut m: Value, k: &str, v: Value| {
            m[k] = v;
            m
        };
        let list = vec![
            msg("6", "manager", now + 60, "오늘 보내 드려요"),
            with(
                msg("5", "manager", now + 50, "진상 고객"),
                "options",
                json!(["private"]),
            ),
            with(
                msg("4", "manager", now + 40, ""),
                "log",
                json!({ "action": "assign" }),
            ),
            msg("3", "bot", now + 30, "무엇을 도와드릴까요?"),
            with(
                msg("7", "bot", now + 70, "내일 도착해요"),
                "options",
                json!(["actAsManager"]),
            ),
            with(
                msg("8", "user", now + 80, ""),
                "files",
                json!([{ "id": "f" }]),
            ),
            with(
                msg("9", "user", now + 90, "잘못 보냄"),
                "state",
                json!("removed"),
            ),
            msg("1", "user", now, "언제 와요?"),
        ];
        let http = Mock::new(|r: &Req| match r.url.contains("/messages?") {
            true => ok(json!({ "messages": list })),
            false => desk(&[chat("a", "opened", now)], r),
        });
        let p = pull(&http, "k", "s", &Value::Null).unwrap();
        assert!(!p.more);
        let a = &p.asks[0];
        let got: Vec<(&str, bool, &str, bool)> = a
            .messages
            .iter()
            .map(|m| (m.ext_id.as_str(), m.me, m.text.as_str(), m.file))
            .collect();
        assert_eq!(
            got,
            [
                ("1", false, "언제 와요?", false),
                ("6", true, "오늘 보내 드려요", false),
                ("7", true, "내일 도착해요", false),
                ("8", false, "", true)
            ]
        );
        assert_eq!(a.who.name, "김하늘");
        assert_eq!(
            (a.who.tel.as_str(), a.who.email.as_str()),
            ("+821000000000", "buyer@example.com")
        );
        assert_eq!(a.url, "https://desk.channel.io/#/channels/7/user_chats/a");
        assert!(!a.closed && a.messages[0].at.ends_with('Z'));
    }

    #[test]
    fn notices_changes_closes_and_deletions() {
        let now = Utc::now().timestamp_millis();
        let chats = Mutex::new(vec![
            chat("old-open", "opened", now - 20 * DAY),
            chat("b", "opened", now - DAY),
            chat("gone", "snoozed", now - DAY),
            chat("stale", "snoozed", now - 20 * DAY),
            chat("ended", "closed", now - 2 * DAY),
            chat("long-ago", "closed", now - 9 * DAY),
        ]);
        let http = Mock::new(|r: &Req| desk(&chats.lock().unwrap(), r));
        let ids = |p: &Page| -> Vec<(String, bool)> {
            p.asks
                .iter()
                .map(|a| (a.ext_id.clone(), a.closed))
                .collect()
        };
        let p = pull(&http, "k", "s", &Value::Null).unwrap();
        let open = |id: &str| (id.to_string(), false);
        let closed = |id: &str| (id.to_string(), true);
        assert_eq!(
            ids(&p),
            [open("old-open"), open("b"), open("gone"), closed("ended")]
        );

        let p = pull(&http, "k", "s", &p.cursor).unwrap();
        assert_eq!(ids(&p), []);

        *chats.lock().unwrap() = vec![
            chat("old-open", "opened", now + MINUTE),
            chat("b", "closed", now + MINUTE),
            chat("quick", "closed", now + MINUTE),
        ];
        let p = pull(&http, "k", "s", &p.cursor).unwrap();
        let got = ids(&p);
        assert_eq!(got[0], open("old-open"));
        for want in [closed("b"), closed("gone"), closed("quick")] {
            assert!(got.contains(&want), "{want:?} in {got:?}");
        }
        assert!(!p.more);
    }

    #[test]
    fn spreads_a_long_read_over_calls_without_losing_any() {
        let now = Utc::now().timestamp_millis();
        let chats: Vec<Value> = (0..130)
            .map(|i| {
                let state = if i % 3 == 0 { "closed" } else { "opened" };
                chat(&format!("c{i}"), state, now - i * MINUTE)
            })
            .collect();
        let http = Mock::new(|r: &Req| desk(&chats, r));
        let (mut cursor, mut ids, mut rounds) = (Value::Null, vec![], 0);
        loop {
            http.asked.lock().unwrap().clear();
            let p = pull(&http, "k", "s", &cursor).unwrap();
            assert!(http.asked.lock().unwrap().len() <= CALLS + 1);
            ids.extend(p.asks.into_iter().map(|a| a.ext_id));
            cursor = p.cursor;
            rounds += 1;
            if !p.more {
                break;
            }
            assert!(rounds < 20, "never ends");
        }
        assert_eq!(ids.len(), 130);
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 130);
    }

    #[test]
    fn keeps_what_came_before_a_limit() {
        let now = Utc::now().timestamp_millis();
        let chats = [chat("a", "opened", now), chat("b", "opened", now)];
        let http = Mock::new(|r: &Req| match r.url.contains("/b/messages") {
            true => status(429),
            false => desk(&chats, r),
        });
        let p = pull(&http, "k", "s", &Value::Null).unwrap();
        assert!(p.more && p.asks.len() == 1);
        assert_eq!(
            pull(&http, "k", "s", &p.cursor).unwrap_err(),
            Fail::Rate(60)
        );
    }

    #[test]
    fn long_chats_keep_their_beginning() {
        let now = Utc::now().timestamp_millis();
        let http = Mock::new(|r: &Req| {
            if r.url.contains("sortOrder=desc&limit=200") {
                let l: Vec<Value> = (0..200)
                    .map(|i| msg(&format!("n{i}"), "user", now - i, "x"))
                    .collect();
                ok(json!({ "messages": l }))
            } else if r.url.contains("sortOrder=asc&limit=20") {
                ok(
                    json!({ "messages": [msg("first", "user", now - DAY, "처음"), msg("n199", "user", now - 199, "x")] }),
                )
            } else {
                desk(&[chat("a", "opened", now)], r)
            }
        });
        let p = pull(&http, "k", "s", &Value::Null).unwrap();
        assert_eq!(p.asks[0].messages.len(), 201);
        assert_eq!(p.asks[0].messages[0].ext_id, "first");
    }

    #[test]
    fn reply_writes_blocks_as_a_person() {
        let http = Mock::new(|r: &Req| {
            assert_eq!(
                r.url,
                "https://api.channel.io/open/v5/user-chats/a/messages?botName=%ED%95%98%EB%8A%98"
            );
            let Some(Body::Json(b)) = &r.body else {
                panic!()
            };
            assert_eq!(
                b["blocks"],
                json!([
                    { "type": "text", "value": "크기 &lt;L&gt; &amp; M" },
                    { "type": "text", "value": " " },
                    { "type": "text", "value": "감사합니다" }
                ])
            );
            assert_eq!(b["options"], json!(["actAsManager"]));
            ok(json!({ "message": { "id": "m9" } }))
        });
        assert_eq!(
            reply(
                &http,
                "k",
                "s",
                " 하늘 ",
                "a",
                "크기 <L> & M\r\n\r\n감사합니다\n"
            )
            .as_deref(),
            Ok("m9")
        );
        assert_eq!(
            reply(&http, "k", "s", " ", "a", "x"),
            Err(Fail::Said("name".into()))
        );

        let http = Mock::new(|_: &Req| Resp {
            status: 422,
            body: json!({ "errors": [{ "message": "chat is closed" }] })
                .to_string()
                .into_bytes(),
            ..Default::default()
        });
        assert_eq!(
            reply(&http, "k", "s", "하늘", "a", "x"),
            Err(Fail::Said("chat is closed".into()))
        );
    }
}
