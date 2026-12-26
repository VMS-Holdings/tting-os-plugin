//! Freshdesk API v2. Tickets are listed by their last change, oldest first. A listing ends at 300 pages and moves while
//! it is read, so each page starts again from the newest change read so far.
use crate::link::{Ask, Page, Person, Said};
use crate::net::{Body, Fail, Http, Req, json};
use crate::util::{read_time, stamp};
use base64::Engine;
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const PER_PAGE: usize = 100;
/// Credits one `pull` spends before it hands over what it has: the smallest plan has 50 a minute.
const CREDITS: u32 = 40;
/// One for the call and two for each of the two things included.
const LIST_CREDITS: u32 = 5;
/// Pages of 100 messages read of one ticket.
const TALK_PAGES: usize = 10;
const OUTBOUND_EMAIL: i64 = 10;

struct Desk<'a> {
    http: &'a dyn Http,
    /// `acme.freshdesk.com`
    host: String,
    auth: String,
    spent: u32,
}

/// `acme`, `acme.freshdesk.com` or an address copied from the browser. The key goes only to freshdesk.com.
fn host(domain: &str) -> Result<String, Fail> {
    let d = domain.trim().to_lowercase();
    let d = d
        .strip_prefix("https://")
        .or_else(|| d.strip_prefix("http://"))
        .unwrap_or(&d);
    let d = d.split(['/', '?', '#']).next().unwrap_or_default();
    let name = d.strip_suffix(".freshdesk.com").unwrap_or(d);
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(Fail::Said("domain".into()));
    }
    Ok(format!("{name}.freshdesk.com"))
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn time(v: &Value) -> String {
    v.as_str()
        .and_then(read_time)
        .map(stamp)
        .unwrap_or_default()
}

fn has_file(v: &Value, html: &str) -> bool {
    v["attachments"].as_array().is_some_and(|a| !a.is_empty())
        || v[html].as_str().is_some_and(|h| h.contains("<img"))
}

impl<'a> Desk<'a> {
    fn new(http: &'a dyn Http, domain: &str, key: &str) -> Result<Self, Fail> {
        let auth = base64::engine::general_purpose::STANDARD.encode(format!("{}:X", key.trim()));
        Ok(Desk {
            http,
            host: host(domain)?,
            auth: format!("Basic {auth}"),
            spent: 0,
        })
    }

    fn sign(&self, r: Req) -> Req {
        r.header("Authorization", self.auth.as_str())
            .header("Accept", "application/json")
    }

    fn url(&self, path: &str) -> String {
        format!("https://{}/api/v2{path}", self.host)
    }

    fn get(&mut self, path: &str, credits: u32) -> Result<Value, Fail> {
        self.spent += credits;
        json(self.http.send(self.sign(Req::get(self.url(path))))?)
    }

    fn list(&mut self, since: &str, page: usize) -> Result<Vec<Value>, Fail> {
        let path = format!(
            "/tickets?updated_since={}&order_by=updated_at&order_type=asc&per_page={PER_PAGE}&page={page}&include=requester,description",
            since.replace(':', "%3A")
        );
        match self.get(&path, LIST_CREDITS)? {
            Value::Array(a) => Ok(a),
            _ => Err(Fail::Bad),
        }
    }

    /// `None`: the ticket has nothing a customer can see, or was deleted meanwhile.
    fn ask(&mut self, t: &Value) -> Result<Option<Ask>, Fail> {
        let id = text(&t["id"]);
        let mut messages = vec![];
        let first = Said {
            ext_id: format!("ticket-{id}"),
            at: time(&t["created_at"]),
            me: t["source"].as_i64() == Some(OUTBOUND_EMAIL),
            text: text(&t["description_text"]),
            file: has_file(t, "description"),
        };
        if !first.text.is_empty() || first.file {
            messages.push(first);
        }
        for n in 1..=TALK_PAGES {
            let path = format!("/tickets/{id}/conversations?per_page={PER_PAGE}&page={n}");
            let v = match self.get(&path, 1) {
                Err(Fail::Gone) => return Ok(None),
                r => r?,
            };
            let list = v.as_array().ok_or(Fail::Bad)?;
            messages.extend(
                list.iter()
                    .filter(|m| m["private"] != true)
                    .map(|m| Said {
                        ext_id: text(&m["id"]),
                        at: time(&m["created_at"]),
                        me: m["incoming"] != true,
                        text: text(&m["body_text"]),
                        file: has_file(m, "body"),
                    })
                    .filter(|m| !m.text.is_empty() || m.file),
            );
            if list.len() < PER_PAGE {
                break;
            }
        }
        if messages.is_empty() {
            return Ok(None);
        }
        messages.sort_by(|a, b| a.at.cmp(&b.at));
        let r = &t["requester"];
        let tel = text(&r["mobile"]);
        Ok(Some(Ask {
            who: Person {
                ext_id: text(&t["requester_id"]),
                name: text(&r["name"]),
                tel: if tel.is_empty() {
                    text(&r["phone"])
                } else {
                    tel
                },
                email: text(&r["email"]),
            },
            subject: text(&t["subject"]),
            url: format!("https://{}/helpdesk/tickets/{id}", self.host),
            messages,
            closed: matches!(t["status"].as_i64(), Some(4 | 5)),
            ext_id: id,
        }))
    }
}

/// The account name, when the keys work.
pub fn check(http: &dyn Http, domain: &str, key: &str) -> Result<String, Fail> {
    let mut d = Desk::new(http, domain, key)?;
    let r = http.send(d.sign(Req::get(d.url("/account"))))?;
    match r.status {
        // Reading the account takes an admin; the key of an agent still works for tickets.
        403 => {
            d.get("/agents/me", 1)?;
            Ok(d.host)
        }
        404 => Err(Fail::Said("domain".into())),
        _ => Ok(match text(&json(r)?["account_name"]) {
            n if n.is_empty() => d.host,
            n => n,
        }),
    }
}

/// Conversations changed since the cursor (`Null`: the last 7 days).
pub fn pull(http: &dyn Http, domain: &str, key: &str, cursor: &Value) -> Result<Page, Fail> {
    let mut d = Desk::new(http, domain, key)?;
    // Several tickets can change in one second, and a change can be listed late.
    let overlap = Duration::seconds(60);
    let start = cursor["high"]
        .as_str()
        .and_then(read_time)
        .unwrap_or_else(|| Utc::now() - Duration::days(7));
    let mut high = start;
    let mut done: BTreeMap<String, String> =
        serde_json::from_value(cursor["done"].clone()).unwrap_or_default();
    let mut asks = vec![];
    let mut page = 1;
    let more = 'read: loop {
        let from = high - overlap;
        let list = match d.list(&stamp(from), page) {
            Err(e) if asks.is_empty() && high == start => return Err(e),
            Err(_) => break true,
            Ok(l) => l,
        };
        for t in &list {
            let (id, at) = (text(&t["id"]), text(&t["updated_at"]));
            if done.get(&id) == Some(&at) {
                continue;
            }
            if d.spent >= CREDITS {
                break 'read true;
            }
            match d.ask(t) {
                Err(e) if asks.is_empty() && high == start => return Err(e),
                Err(_) => break 'read true,
                Ok(a) => asks.extend(a),
            }
            high = read_time(&at).map_or(high, |t| t.max(high));
            done.insert(id, at);
        }
        if list.len() < PER_PAGE {
            break false;
        }
        if d.spent + LIST_CREDITS > CREDITS {
            break true;
        }
        page = if high - overlap > from { 1 } else { page + 1 };
    };
    done.retain(|_, at| read_time(at).is_some_and(|t| t >= high - overlap));
    Ok(Page {
        asks,
        cursor: json!({ "high": stamp(high), "done": done }),
        more,
    })
}

fn html(s: &str) -> String {
    s.trim()
        .replace("\r\n", "\n")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\n', "<br>")
}

/// Sends a reply. The answer is the service's key of the message, empty when it was sent but the key was not told.
pub fn reply(
    http: &dyn Http,
    domain: &str,
    key: &str,
    ext_id: &str,
    text: &str,
) -> Result<String, Fail> {
    let d = Desk::new(http, domain, key)?;
    if ext_id.is_empty() || !ext_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Fail::Gone);
    }
    let url = d.url(&format!("/tickets/{ext_id}/reply"));
    let r = http.send(d.sign(Req::post(url, Body::Json(json!({ "body": html(text) })))))?;
    let v: Value = serde_json::from_slice(&r.body).unwrap_or_default();
    match r.status {
        200..=299 => Ok(self::text(&v["id"])),
        400 => {
            let said = [&v["errors"][0]["message"], &v["description"]]
                .iter()
                .map(|v| self::text(v))
                .find(|s| !s.is_empty());
            Err(said.map_or(Fail::Http(400), Fail::Said))
        }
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

    fn at(minute: i64) -> String {
        stamp(Utc::now() - Duration::hours(2) + Duration::minutes(minute))
    }

    fn ticket(id: i64, updated: &str) -> Value {
        json!({ "id": id, "subject": format!("문의 {id}"), "status": 2, "source": 1, "requester_id": 5,
            "description_text": "언제 와요?", "created_at": updated, "updated_at": updated,
            "requester": { "id": 5, "name": "김하늘", "email": "buyer@example.com", "mobile": null, "phone": "02-000-0000" } })
    }

    /// Tickets answered like the API does: changed since, oldest change first, 100 a page.
    fn desk(tickets: &[Value], r: &Req) -> Resp {
        let u = url::Url::parse(&r.url).unwrap();
        let q = |k: &str| u.query_pairs().find(|(n, _)| n == k).unwrap().1.to_string();
        if u.path() != "/api/v2/tickets" {
            return ok(json!([]));
        }
        assert_eq!(
            (q("order_by").as_str(), q("order_type").as_str()),
            ("updated_at", "asc")
        );
        let mut l: Vec<&Value> = tickets
            .iter()
            .filter(|t| text(&t["updated_at"]) >= q("updated_since"))
            .collect();
        l.sort_by_key(|t| text(&t["updated_at"]));
        let page: usize = q("page").parse().unwrap();
        ok(json!(
            l.iter()
                .skip((page - 1) * PER_PAGE)
                .take(PER_PAGE)
                .collect::<Vec<_>>()
        ))
    }

    #[test]
    fn takes_the_domain_as_people_write_it() {
        for d in [
            "acme",
            " Acme.freshdesk.com ",
            "https://acme.freshdesk.com/a/tickets/1?x=1",
            "http://acme.freshdesk.com",
        ] {
            assert_eq!(host(d).as_deref(), Ok("acme.freshdesk.com"), "{d}");
        }
        for d in [
            "",
            "freshdesk.com",
            "acme.example.com",
            "acme.freshdesk.com.example.com",
            "https://acme.freshdesk.com@example.com",
            "example.com/.freshdesk.com",
            "acme.freshdesk.com:8080",
        ] {
            assert_eq!(host(d), Err(Fail::Said("domain".into())), "{d}");
        }
    }

    #[test]
    fn check_works_for_admins_and_agents() {
        let http = Mock::new(|r: &Req| {
            // `k:X`
            assert!(
                r.headers
                    .contains(&("Authorization".into(), "Basic azpY".into()))
            );
            ok(json!({ "account_name": "하늘상점" }))
        });
        assert_eq!(check(&http, "acme", "k").as_deref(), Ok("하늘상점"));
        let http = Mock::new(|r: &Req| match r.url.ends_with("/account") {
            true => status(403),
            false => ok(json!({ "id": 1 })),
        });
        assert_eq!(
            check(&http, "acme", "k").as_deref(),
            Ok("acme.freshdesk.com")
        );
        let http = Mock::new(|_: &Req| status(401));
        assert_eq!(check(&http, "acme", "k"), Err(Fail::Auth));
        let http = Mock::new(|_: &Req| status(404));
        assert_eq!(check(&http, "acme", "k"), Err(Fail::Said("domain".into())));
    }

    #[test]
    fn reads_a_ticket_without_private_notes() {
        let mut t = ticket(1, &at(0));
        t["status"] = json!(5);
        let http = Mock::new(|r: &Req| match r.url.contains("/conversations") {
            true => ok(json!([
                { "id": 12, "incoming": false, "private": false, "source": 0, "body_text": "내일 도착해요", "created_at": at(2) },
                { "id": 11, "incoming": false, "private": true, "source": 2, "body_text": "재고 확인", "created_at": at(1) },
                { "id": 13, "incoming": true, "private": false, "source": 0, "body_text": "", "body": "<img src=\"x\">", "created_at": at(3) }
            ])),
            false => desk(std::slice::from_ref(&t), r),
        });
        let p = pull(&http, "acme", "k", &Value::Null).unwrap();
        let a = &p.asks[0];
        let got: Vec<(&str, bool, &str, bool)> = a
            .messages
            .iter()
            .map(|m| (m.ext_id.as_str(), m.me, m.text.as_str(), m.file))
            .collect();
        assert_eq!(
            got,
            [
                ("ticket-1", false, "언제 와요?", false),
                ("12", true, "내일 도착해요", false),
                ("13", false, "", true)
            ]
        );
        assert!(a.closed && !p.more);
        assert_eq!(
            (a.subject.as_str(), a.who.tel.as_str()),
            ("문의 1", "02-000-0000")
        );
        assert_eq!(a.url, "https://acme.freshdesk.com/helpdesk/tickets/1");
    }

    #[test]
    fn reads_each_change_once_and_loses_none() {
        // 250 changes, 120 of them in the same second.
        let tickets: Mutex<Vec<Value>> = Mutex::new(
            (0..250)
                .map(|i| {
                    ticket(
                        i,
                        &at(if (50..170).contains(&i) {
                            50
                        } else {
                            i.min(110)
                        }),
                    )
                })
                .collect(),
        );
        let http = Mock::new(|r: &Req| desk(&tickets.lock().unwrap(), r));
        let (mut cursor, mut ids, mut rounds) = (Value::Null, vec![], 0);
        loop {
            http.asked.lock().unwrap().clear();
            let p = pull(&http, "acme", "k", &cursor).unwrap();
            assert!(http.asked.lock().unwrap().len() <= CREDITS as usize);
            ids.extend(p.asks.into_iter().map(|a| a.ext_id));
            cursor = p.cursor;
            rounds += 1;
            if !p.more {
                break;
            }
            assert!(rounds < 30, "never ends");
        }
        assert_eq!(ids.len(), 250);
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 250);

        tickets.lock().unwrap()[3]["updated_at"] = json!(at(119));
        let p = pull(&http, "acme", "k", &cursor).unwrap();
        assert_eq!(p.asks.len(), 1);
        assert_eq!(p.asks[0].ext_id, "3");
        let p = pull(&http, "acme", "k", &p.cursor).unwrap();
        assert!(p.asks.is_empty() && !p.more);
    }

    #[test]
    fn keeps_what_came_before_a_limit() {
        let tickets = [ticket(1, &at(0)), ticket(2, &at(5))];
        let http = Mock::new(|r: &Req| match r.url.contains("/2/conversations") {
            true => Resp {
                status: 429,
                headers: [("retry-after".to_string(), "34".to_string())].into(),
                body: vec![],
            },
            false => desk(&tickets, r),
        });
        let p = pull(&http, "acme", "k", &Value::Null).unwrap();
        assert!(p.more && p.asks.len() == 1);
        assert_eq!(
            pull(&http, "acme", "k", &p.cursor).unwrap_err(),
            Fail::Rate(34)
        );
    }

    #[test]
    fn reply_is_written_as_html() {
        let http = Mock::new(|r: &Req| {
            assert_eq!(r.url, "https://acme.freshdesk.com/api/v2/tickets/7/reply");
            let Some(Body::Json(b)) = &r.body else {
                panic!()
            };
            assert_eq!(b["body"], "크기 &lt;L&gt; &amp; M<br><br>감사합니다");
            Resp {
                status: 201,
                ..ok(json!({ "id": 40 }))
            }
        });
        assert_eq!(
            reply(&http, "acme", "k", "7", "크기 <L> & M\r\n\r\n감사합니다\n").as_deref(),
            Ok("40")
        );
        assert_eq!(reply(&http, "acme", "k", "7/../8", "x"), Err(Fail::Gone));
        let http = Mock::new(|_: &Req| {
            Resp {
            status: 400,
            body: json!({ "description": "Validation failed", "errors": [{ "field": "body", "message": "It should not be blank" }] })
                .to_string()
                .into_bytes(),
            ..Default::default()
        }
        });
        assert_eq!(
            reply(&http, "acme", "k", "7", ""),
            Err(Fail::Said("It should not be blank".into()))
        );
    }
}
