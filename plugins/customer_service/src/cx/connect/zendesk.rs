//! Zendesk cursor-based incremental ticket export. The first page starts at `start_time`; later pages and later
//! syncs go on from `after_cursor`. Changed tickets come again and replace the stored ones; deleted ones are removed.
use super::*;
use crate::cx::connect::channeltalk::body_of;
use crate::cx::model::{Account, Message, Ticket};
use crate::cx::util::{base64, to_unix};
use serde_json::json;
use std::collections::HashMap;

pub struct Zendesk;

pub fn base(c: &Creds) -> String {
    format!("https://{}.zendesk.com/api/v2", c.domain.trim())
}

pub fn headers(c: &Creds) -> Vec<(String, String)> {
    let token = base64(format!("{}/token:{}", c.email.trim(), c.key.trim()).as_bytes());
    vec![
        ("Authorization".into(), format!("Basic {token}")),
        ("Accept".into(), "application/json".into()),
    ]
}

fn channel_of(via: &str) -> &'static str {
    match via {
        "email" => "email",
        "voice" => "phone",
        "chat" | "native_messaging" | "messaging" => "chat",
        "web" | "web_form" | "web_widget" | "api" => "web",
        _ => "other",
    }
}

impl Source for Zendesk {
    fn step(
        &self,
        http: &dyn Http,
        c: &Creds,
        cursor: &Value,
        since: NaiveDateTime,
    ) -> Result<Step, String> {
        let h = headers(c);
        let b = base(c);
        // A page left in the middle goes on from ticket `skip`; the first page keeps its start time.
        let skip = cursor["skip"].as_u64().unwrap_or(0) as usize;
        let start = cursor["start"].as_i64().unwrap_or_else(|| to_unix(since));
        let url = match cursor["after"].as_str() {
            Some(after) => format!(
                "{b}/incremental/tickets/cursor.json?per_page=100&cursor={}&include=metric_sets,users",
                encode(after)
            ),
            None => format!(
                "{b}/incremental/tickets/cursor.json?per_page=100&start_time={start}&include=metric_sets,users"
            ),
        };
        let here = json!({ "after": cursor["after"], "start": start });
        let inside = |i: usize| {
            let mut c = here.clone();
            c["skip"] = json!(i);
            c
        };
        let mut calls = 0;
        let v = match check(http.get(&url, &h)?)? {
            Ok(v) => v,
            Err(wait) => return Ok(Step::Wait(wait)),
        };
        let users: HashMap<String, &Value> = v["users"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| (text(&u["id"]), u))
            .collect();
        let metrics: HashMap<String, &Value> = v["metric_sets"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| (text(&m["ticket_id"]), m))
            .collect();
        let is_agent = |id: &str| {
            users
                .get(id)
                .is_some_and(|u| matches!(u["role"].as_str(), Some("agent") | Some("admin")))
        };
        let mut batch = Batch::default();
        for u in users
            .values()
            .filter(|u| matches!(u["role"].as_str(), Some("agent") | Some("admin")))
        {
            batch.accounts.push(Account {
                id: format!("zendesk:{}", text(&u["id"])),
                source: "zendesk".into(),
                ext_id: text(&u["id"]),
                name: text(&u["name"]),
                email: text(&u["email"]),
                kind: "agent".into(),
                ..Default::default()
            });
        }
        for (i, t) in v["tickets"].as_array().into_iter().flatten().enumerate() {
            if i < skip {
                continue;
            }
            let id = text(&t["id"]);
            if t["status"] == "deleted" {
                batch.deleted.push(format!("zendesk:{id}"));
                continue;
            }
            if calls >= ZENDESK_CALLS {
                return Ok(Step::Partial {
                    batch,
                    cursor: inside(i),
                    wait: 60,
                });
            }
            let mut comments: Vec<Value> = vec![];
            // A page holds up to 100 comments; a long ticket has more.
            for n in 1..=5 {
                calls += 1;
                match check(http.get(
                    &format!(
                        "{b}/tickets/{}/comments.json?per_page=100&page={n}",
                        encode(&id)
                    ),
                    &h,
                )?)? {
                    Ok(v) => {
                        comments.extend(v["comments"].as_array().cloned().unwrap_or_default());
                        if v["next_page"].as_str().is_none() {
                            break;
                        }
                    }
                    Err(wait) => {
                        return Ok(Step::Partial {
                            batch,
                            cursor: inside(i),
                            wait,
                        });
                    }
                }
            }
            let messages: Vec<Message> = comments
                .iter()
                .filter(|m| m["public"].as_bool() != Some(false))
                .map(|m| {
                    let author = text(&m["author_id"]);
                    let agent = is_agent(&author);
                    Message {
                        at: time(&m["created_at"]).unwrap_or_default(),
                        sender: if agent { "agent" } else { "customer" }.into(),
                        account: if agent {
                            format!("zendesk:{author}")
                        } else {
                            String::new()
                        },
                        text: opt_text(&m["plain_body"]).unwrap_or_else(|| text(&m["body"])),
                    }
                })
                .collect();
            let created = time(&t["created_at"]).unwrap_or_default();
            let m = metrics.get(&id);
            let reply = m.and_then(|m| m["reply_time_in_minutes"]["calendar"].as_f64());
            let first_response_at = reply
                .and_then(|r| {
                    crate::cx::util::parse(&created)
                        .map(|c| fmt(c + Duration::seconds((r * 60.0) as i64)))
                })
                .or_else(|| {
                    messages
                        .iter()
                        .find(|x| x.sender == "agent")
                        .map(|x| x.at.clone())
                });
            let requester = users.get(&text(&t["requester_id"]));
            let status = text(&t["status"]);
            let solved = m.and_then(|m| time(&m["solved_at"]));
            let closed = if status == "closed" || status == "solved" {
                solved.clone().or_else(|| time(&t["updated_at"]))
            } else {
                None
            };
            let csat = match t["satisfaction_rating"]["score"].as_str() {
                Some("good") => Some(5.0),
                Some("bad") => Some(1.0),
                _ => None,
            };
            let submitter = text(&t["submitter_id"]);
            let ticket = Ticket {
                source: "zendesk".into(),
                ext_id: id,
                channel: channel_of(t["via"]["channel"].as_str().unwrap_or_default()).into(),
                status,
                tags: t["tags"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(text)
                    .collect(),
                customer_key: requester
                    .and_then(|u| opt_text(&u["email"]))
                    .unwrap_or_else(|| text(&t["requester_id"])),
                customer_name: requester.and_then(|u| opt_text(&u["name"])),
                customer_email: requester.and_then(|u| opt_text(&u["email"])),
                customer_phone: requester.and_then(|u| opt_text(&u["phone"])),
                first_speaker: if !submitter.is_empty()
                    && submitter != text(&t["requester_id"])
                    && is_agent(&submitter)
                {
                    "agent"
                } else {
                    "customer"
                }
                .into(),
                start_agent: messages
                    .iter()
                    .find(|x| x.sender == "agent")
                    .map(|x| x.account.clone())
                    .unwrap_or_default(),
                end_agent: opt_text(&t["assignee_id"])
                    .map(|a| format!("zendesk:{a}"))
                    .unwrap_or_default(),
                created_at: created,
                updated_at: time(&t["updated_at"]).unwrap_or_default(),
                first_response_at,
                resolved_at: solved,
                closed_at: closed,
                last_message_at: messages.last().map(|x| x.at.clone()),
                reopens: m.and_then(|m| m["reopens"].as_i64()).unwrap_or(0),
                csat,
                csat_comment: opt_text(&t["satisfaction_rating"]["comment"]),
                subject: text(&t["subject"]),
                body: if messages.is_empty() {
                    text(&t["description"])
                } else {
                    body_of(&messages)
                },
                ..Default::default()
            };
            batch.tickets.push((ticket, messages));
        }
        let after =
            opt_text(&v["after_cursor"]).or_else(|| cursor["after"].as_str().map(String::from));
        let done = v["end_of_stream"].as_bool().unwrap_or(true);
        if !done && calls >= ZENDESK_CALLS / 2 {
            // Many calls this minute: the next page waits for the next one.
            return Ok(Step::Partial {
                batch,
                cursor: json!({ "after": after }),
                wait: 60,
            });
        }
        Ok(Step::Page {
            batch,
            cursor: json!({ "after": after }),
            done,
        })
    }
}
