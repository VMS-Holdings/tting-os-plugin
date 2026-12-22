//! Channel Talk Open API v5. The chat list has no date or update filter, and its order (newest created or newest
//! changed) is not documented, so a sync does not rely on it:
//! 1. `opened` and `snoozed` are listed to the end; a chat is read only when its update time differs from the stored one.
//! 2. Chats stored as open that neither list had are asked for one by one: that is how a close is noticed.
//! 3. `closed` is listed until a whole page is older than the last sync by both times, and once a day for 30 days back,
//!    for chats that came and ended between two syncs.
//!
//! Kakao chats received through Channel Talk come in here with the `kakao` channel.
use super::*;
use crate::cx::model::{Account, Message, Ticket};
use serde_json::json;
use std::collections::{HashMap, HashSet};

pub struct ChannelTalk;

pub const BASE: &str = "https://api.channel.io/open/v5";
const PHASES: [&str; 4] = ["opened", "snoozed", "check", "closed"];
pub const PAGE: usize = 100;
/// Messages kept of one chat: the newest ones, and the first few when there are more.
pub const RECENT: usize = 200;
const FIRST: usize = 20;
/// Calls for single chats and messages one step may make. The API allows 1,000 at once and refills every second.
pub const CHANNELTALK_CALLS: usize = 300;
/// How far back the daily look through the closed list goes.
const SWEEP_DAYS: i64 = 30;

fn headers(c: &Creds) -> Vec<(String, String)> {
    vec![
        ("x-access-key".into(), c.key.clone()),
        ("x-access-secret".into(), c.secret.clone()),
        ("Accept".into(), "application/json".into()),
    ]
}

fn channel_of(chat: &Value) -> String {
    let medium = [
        &chat["source"]["medium"]["mediumType"],
        &chat["contactMediumType"],
        &chat["medium"]["mediumType"],
    ]
    .iter()
    .map(|v| text(v).to_lowercase())
    .find(|s| !s.is_empty())
    .unwrap_or_default();
    if medium.contains("kakao") {
        "kakao"
    } else if medium.contains("phone") || medium.contains("call") {
        "phone"
    } else if medium.contains("email") {
        "email"
    } else {
        "chat"
    }
    .into()
}

/// The newest of the times that move when something happens in a chat.
fn updated_of(chat: &Value) -> String {
    [
        "updatedAt",
        "frontUpdatedAt",
        "deskUpdatedAt",
        "closedAt",
        "openedAt",
        "createdAt",
    ]
    .iter()
    .filter_map(|k| time(&chat[*k]))
    .max()
    .unwrap_or_default()
}

fn message_of(m: &Value, created: &str) -> Option<Message> {
    // A private note is written for the team: it is not an answer.
    let private = m["options"]
        .as_array()
        .is_some_and(|o| o.iter().any(|x| x == "private"));
    if private {
        return None;
    }
    let text = opt_text(&m["plainText"]).or_else(|| opt_text(&m["message"]));
    // A photo or file without words still is a message.
    if text.is_none() && m["files"].as_array().is_none_or(|f| f.is_empty()) {
        return None;
    }
    let sender = match super::text(&m["personType"]).as_str() {
        "user" => "customer",
        "manager" => "agent",
        "bot" => "bot",
        _ => "system",
    };
    Some(Message {
        at: time(&m["createdAt"]).unwrap_or_else(|| created.to_string()),
        sender: sender.into(),
        account: if sender == "agent" {
            format!("channeltalk:{}", super::text(&m["personId"]))
        } else {
            String::new()
        },
        text: text.unwrap_or_default(),
    })
}

/// Calls of one step. `Err(wait)` inside means the source said to slow down.
struct Calls<'a> {
    http: &'a dyn Http,
    headers: Vec<(String, String)>,
    used: usize,
}

impl Calls<'_> {
    fn get(&mut self, path: &str) -> Result<Result<Value, u64>, String> {
        self.used += 1;
        check(self.http.get(&format!("{BASE}{path}"), &self.headers)?)
    }

    /// The newest messages, oldest first, with the first ones of the chat in front when it is longer. `None`: the chat
    /// is listed but its messages are not there (404), which must not stop the others.
    fn messages(&mut self, id: &str) -> Result<Result<Option<Vec<Value>>, u64>, String> {
        let path = format!("/user-chats/{}/messages", encode(id));
        self.used += 1;
        let r = self.http.get(
            &format!("{BASE}{path}?sortOrder=desc&limit={RECENT}"),
            &self.headers,
        )?;
        if r.status == 404 {
            return Ok(Ok(None));
        }
        let v = match check(r)? {
            Ok(v) => v,
            Err(w) => return Ok(Err(w)),
        };
        let mut list: Vec<Value> = v["messages"].as_array().cloned().unwrap_or_default();
        if list.len() >= RECENT {
            let v = match self.get(&format!("{path}?sortOrder=asc&limit={FIRST}"))? {
                Ok(v) => v,
                Err(w) => return Ok(Err(w)),
            };
            let have: HashSet<String> = list.iter().map(|m| text(&m["id"])).collect();
            list.extend(
                v["messages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|m| !have.contains(&text(&m["id"])))
                    .cloned(),
            );
        }
        // Sorted here as well, so the order the API answers in does not matter.
        list.sort_by_key(|m| m["createdAt"].as_i64().unwrap_or(0));
        Ok(Ok(Some(list)))
    }
}

/// One chat with its messages as a conversation.
fn ticket_of(chat: &Value, user: Option<&Value>, raw: &[Value]) -> (Ticket, Vec<Message>) {
    let id = text(&chat["id"]);
    let state = text(&chat["state"]);
    let created = time(&chat["createdAt"]).unwrap_or_default();
    let updated = updated_of(chat);
    let messages: Vec<Message> = raw.iter().filter_map(|m| message_of(m, &created)).collect();
    let first = messages
        .iter()
        .find(|m| m.sender == "customer" || m.sender == "agent");
    let first_agent = messages.iter().find(|m| m.sender == "agent");
    let last_agent = messages.iter().rev().find(|m| m.sender == "agent");
    let first_customer_at = messages
        .iter()
        .find(|m| m.sender == "customer")
        .map(|m| m.at.clone());
    let profile = user.map(|u| &u["profile"]);
    let assignee = opt_text(&chat["assigneeId"]).map(|a| format!("channeltalk:{a}"));
    let first_reply = time(&chat["firstRepliedAtAfterOpen"])
        .or_else(|| time(&chat["firstRepliedAt"]))
        .or_else(|| {
            let after = first_customer_at.clone()?;
            messages
                .iter()
                .find(|m| m.sender == "agent" && m.at >= after)
                .map(|m| m.at.clone())
        });
    let csat = chat["profile"]["csat"]
        .as_f64()
        .or_else(|| chat["csat"].as_f64());
    let t = Ticket {
        source: "channeltalk".into(),
        ext_id: id,
        channel: channel_of(chat),
        status: state.clone(),
        tags: chat["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .map(text)
            .filter(|s| !s.is_empty())
            .collect(),
        customer_key: user
            .and_then(|u| opt_text(&u["memberId"]))
            .or_else(|| profile.and_then(|p| opt_text(&p["email"])))
            .or_else(|| opt_text(&chat["userId"]))
            .unwrap_or_default(),
        customer_name: user.and_then(|u| opt_text(&u["name"])),
        customer_email: profile.and_then(|p| opt_text(&p["email"])),
        customer_phone: profile.and_then(|p| opt_text(&p["mobileNumber"])),
        first_speaker: if first.map(|m| m.sender.as_str()) == Some("agent") {
            "agent"
        } else {
            "customer"
        }
        .into(),
        start_agent: first_agent.map(|m| m.account.clone()).unwrap_or_default(),
        end_agent: assignee
            .or_else(|| last_agent.map(|m| m.account.clone()))
            .unwrap_or_default(),
        created_at: created.clone(),
        updated_at: updated,
        first_response_at: first_reply,
        resolved_at: None,
        // A reopened chat keeps its old closedAt: only a closed one is closed.
        closed_at: if state == "closed" {
            time(&chat["closedAt"]).or_else(|| Some(updated_of(chat)))
        } else {
            None
        },
        last_message_at: messages.last().map(|m| m.at.clone()),
        csat,
        csat_comment: opt_text(&chat["profile"]["csatComment"]),
        subject: String::new(),
        body: body_of(&messages),
        url: opt_text(&chat["channelId"])
            .map(|c| {
                format!(
                    "https://desk.channel.io/#/channels/{c}/user_chats/{}",
                    text(&chat["id"])
                )
            })
            .unwrap_or_default(),
        ..Default::default()
    };
    (t, messages)
}

impl Source for ChannelTalk {
    fn step(
        &self,
        http: &dyn Http,
        c: &Creds,
        cursor: &Value,
        since: NaiveDateTime,
    ) -> Result<Step, String> {
        self.step_with(http, c, cursor, since, &Nothing)
    }

    /// `cursor`: `{ scan, phase, next, high, scan_high, sweep, swept_at }`. `scan` is when this pass over the lists
    /// started. A cursor of an earlier release has no `scan`: a new pass starts, keeping its `high`.
    fn step_with(
        &self,
        http: &dyn Http,
        c: &Creds,
        cursor: &Value,
        since: NaiveDateTime,
        known: &dyn Known,
    ) -> Result<Step, String> {
        let mut calls = Calls {
            http,
            headers: headers(c),
            used: 0,
        };
        let mut batch = Batch::default();
        let mut cur = cursor.clone();
        if cur["scan"].as_str().is_none() {
            match calls.get("/managers?limit=500")? {
                Ok(v) => {
                    for m in v["managers"].as_array().into_iter().flatten() {
                        batch.accounts.push(Account {
                            id: format!("channeltalk:{}", text(&m["id"])),
                            source: "channeltalk".into(),
                            ext_id: text(&m["id"]),
                            name: text(&m["name"]),
                            email: text(&m["email"]),
                            kind: "agent".into(),
                            ..Default::default()
                        });
                    }
                }
                Err(wait) => return Ok(Step::Wait(wait)),
            }
            let now = now_local();
            let swept = cursor["swept_at"].as_str().and_then(crate::cx::util::parse);
            cur = json!({
                "scan": fmt(now), "phase": 0, "next": null, "high": cursor["high"], "scan_high": null,
                "swept_at": cursor["swept_at"], "sweep": swept.is_none_or(|t| now - t >= Duration::hours(24)),
            });
        }
        let phase = (cur["phase"].as_u64().unwrap_or(0) as usize).min(PHASES.len() - 1);
        let scan = cur["scan"].as_str().unwrap_or_default().to_string();
        let since_text = fmt(since);

        if PHASES[phase] == "check" {
            for id in known.unseen(&scan, PAGE) {
                let r = calls.http.get(
                    &format!("{BASE}/user-chats/{}", encode(&id)),
                    &calls.headers,
                )?;
                calls.used += 1;
                // Not in the open lists and no longer there: it has ended.
                if r.status == 404 {
                    batch.ended.push(id.clone());
                    batch.seen.push(id);
                    continue;
                }
                let v = match check(r)? {
                    Ok(v) => v,
                    Err(wait) => {
                        return Ok(Step::Partial {
                            batch,
                            cursor: cur,
                            wait,
                        });
                    }
                };
                let chat = if v["userChat"].is_object() {
                    &v["userChat"]
                } else {
                    &v
                };
                let raw = match calls.messages(&id)? {
                    Ok(m) => m,
                    Err(wait) => {
                        return Ok(Step::Partial {
                            batch,
                            cursor: cur,
                            wait,
                        });
                    }
                };
                let user = Some(&v["user"]).filter(|u| u.is_object());
                match raw {
                    Some(raw) => batch.tickets.push(ticket_of(chat, user, &raw)),
                    None if text(&chat["state"]) == "closed" => batch.ended.push(id.clone()),
                    None => {}
                }
                batch.seen.push(id);
            }
            if batch.seen.len() < PAGE {
                cur["phase"] = json!(phase + 1);
            }
            return Ok(Step::Page {
                batch,
                cursor: cur,
                done: false,
            });
        }

        let state = PHASES[phase];
        let mut path = format!("/user-chats?state={state}&sortOrder=desc&limit={PAGE}");
        if let Some(n) = cur["next"].as_str() {
            path.push_str(&format!("&since={}", encode(n)));
        }
        let v = match calls.get(&path)? {
            Ok(v) => v,
            Err(wait) if batch.accounts.is_empty() => return Ok(Step::Wait(wait)),
            Err(wait) => {
                return Ok(Step::Partial {
                    batch,
                    cursor: cur,
                    wait,
                });
            }
        };
        let users: HashMap<String, &Value> = v["users"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| (text(&u["id"]), u))
            .collect();
        // Closed chats: how far back this pass looks. Ten minutes over the last one, for clocks and late updates.
        let back = |t: &str, m: i64| {
            crate::cx::util::parse(t).map_or_else(String::new, |t| fmt(t - Duration::minutes(m)))
        };
        let floor = match cur["high"].as_str() {
            Some(h) if cur["sweep"] == true => {
                let month = fmt(now_local() - Duration::days(SWEEP_DAYS));
                back(h, 10).min(month).max(since_text.clone())
            }
            Some(h) => back(h, 10),
            None => since_text.clone(),
        };
        let chats = v["userChats"].as_array().cloned().unwrap_or_default();
        let mut all_old = !chats.is_empty();
        let mut scan_high = cur["scan_high"].as_str().map(String::from);
        for chat in &chats {
            let id = text(&chat["id"]);
            let created = time(&chat["createdAt"]).unwrap_or_default();
            let updated = updated_of(chat);
            let old = created < floor && updated < floor;
            all_old &= old;
            let stored = known.updated(&id);
            // Outside the period the person chose, unless it is here already.
            if stored.is_none()
                && (if state == "closed" {
                    created < since_text
                } else {
                    updated < since_text
                })
            {
                continue;
            }
            if stored.as_deref() == Some(updated.as_str()) {
                batch.seen.push(id);
            } else {
                if calls.used >= CHANNELTALK_CALLS {
                    // The same page again: what is stored by then is skipped.
                    return Ok(Step::Partial {
                        batch,
                        cursor: cur,
                        wait: 10,
                    });
                }
                let raw = match calls.messages(&id)? {
                    Ok(m) => m,
                    Err(wait) => {
                        return Ok(Step::Partial {
                            batch,
                            cursor: cur,
                            wait,
                        });
                    }
                };
                let user = users.get(&text(&chat["userId"])).copied();
                match raw {
                    Some(raw) => batch.tickets.push(ticket_of(chat, user, &raw)),
                    // What is stored stays; a close is still taken over.
                    None if state == "closed" => batch.ended.push(id.clone()),
                    None => {}
                }
                batch.seen.push(id);
            }
            if state == "closed" && scan_high.as_deref().is_none_or(|s| updated.as_str() > s) {
                scan_high = Some(updated);
            }
        }
        cur["scan_high"] = json!(scan_high);
        // An empty page, or the same place again, is the end whatever `next` says.
        let next = opt_text(&v["next"]).filter(|n| {
            !(state == "closed" && all_old) && !chats.is_empty() && cur["next"].as_str() != Some(n)
        });
        cur["next"] = json!(next);
        if next.is_none() {
            if phase + 1 < PHASES.len() {
                cur["phase"] = json!(phase + 1);
            } else {
                let high = match (cur["high"].as_str(), scan_high.as_deref()) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                }
                // Nothing closed yet: the next pass still starts from this one.
                .unwrap_or(&scan);
                let swept = if cur["sweep"] == true {
                    json!(scan)
                } else {
                    cur["swept_at"].clone()
                };
                return Ok(Step::Page {
                    batch,
                    cursor: json!({ "high": high, "swept_at": swept }),
                    done: true,
                });
            }
        }
        Ok(Step::Page {
            batch,
            cursor: cur,
            done: false,
        })
    }
}

/// What the model reads: each line with who wrote it. A long conversation keeps its start and its newest part.
pub fn body_of(messages: &[Message]) -> String {
    let mut out = String::new();
    for m in messages
        .iter()
        .filter(|m| m.sender == "customer" || m.sender == "agent")
        .filter(|m| !m.text.trim().is_empty())
    {
        out.push_str(if m.sender == "customer" {
            "customer: "
        } else {
            "agent: "
        });
        out.push_str(m.text.trim());
        out.push('\n');
    }
    if out.chars().count() > 6000 {
        crate::cx::ai::both_ends(&out, 6000)
    } else {
        out
    }
}
