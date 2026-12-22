//! Freshdesk tickets by `updated_since`, oldest change first. A listing stops at 300 pages, so the driver moves
//! `updated_since` to the last change it saw and starts again at page 1.
use super::*;
use crate::cx::connect::channeltalk::body_of;
use crate::cx::model::{Account, Message, Ticket};
use crate::cx::util::{base64, to_utc_text};
use serde_json::json;

pub struct Freshdesk;

pub const PER_PAGE: usize = 100;
pub const MAX_PAGE: u64 = 300;

pub fn base(c: &Creds) -> String {
    format!("https://{}.freshdesk.com/api/v2", c.domain.trim())
}

pub fn headers(c: &Creds) -> Vec<(String, String)> {
    let token = base64(format!("{}:X", c.key.trim()).as_bytes());
    vec![
        ("Authorization".into(), format!("Basic {token}")),
        ("Accept".into(), "application/json".into()),
    ]
}

fn channel_of(source: i64) -> &'static str {
    match source {
        1 | 10 => "email",
        2 | 9 => "web",
        3 => "phone",
        7 => "chat",
        _ => "other",
    }
}

impl Source for Freshdesk {
    fn step(
        &self,
        http: &dyn Http,
        c: &Creds,
        cursor: &Value,
        since: NaiveDateTime,
    ) -> Result<Step, String> {
        let h = headers(c);
        let b = base(c);
        let mut batch = Batch::default();
        let page = cursor["page"].as_u64().unwrap_or(1).max(1);
        let from = cursor["since"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| to_utc_text(since));
        // The agent list again once a day: people join.
        let now = now_local();
        let agents_at = cursor["agents_at"]
            .as_str()
            .and_then(crate::cx::util::parse);
        let mut read_at = cursor["agents_at"].clone();
        let skip = cursor["skip"].as_u64().unwrap_or(0) as usize;
        if page == 1 && skip == 0 && agents_at.is_none_or(|t| now - t >= Duration::hours(24)) {
            read_at = json!(fmt(now));
            // Only admins may list agents. Without the list, names stay empty and tickets still come in.
            let r = http.get(&format!("{b}/agents?per_page=100"), &h)?;
            let r = if r.status == 403 {
                Ok(Ok(json!([])))
            } else {
                check(r)
            };
            match r? {
                Ok(v) => {
                    for a in v.as_array().into_iter().flatten() {
                        batch.accounts.push(Account {
                            id: format!("freshdesk:{}", text(&a["id"])),
                            source: "freshdesk".into(),
                            ext_id: text(&a["id"]),
                            name: text(&a["contact"]["name"]),
                            email: text(&a["contact"]["email"]),
                            kind: "agent".into(),
                            ..Default::default()
                        });
                    }
                }
                Err(wait) => return Ok(Step::Wait(wait)),
            }
        }
        let url = format!(
            "{b}/tickets?updated_since={}&order_by=updated_at&order_type=asc&per_page={PER_PAGE}&page={page}&include=stats,requester,description",
            encode(&from)
        );
        let v = match check(http.get(&url, &h)?)? {
            Ok(v) => v,
            Err(wait) => return Ok(Step::Wait(wait)),
        };
        let list = v.as_array().cloned().unwrap_or_default();
        let mut last_update = cursor["last"].as_str().map(String::from);
        // A page left in the middle goes on from ticket `skip`.
        let mut calls = 0;
        for (i, t) in list.iter().enumerate() {
            if i < skip {
                continue;
            }
            let inside = |last: &Option<String>| json!({ "since": from, "page": page, "last": last, "skip": i, "agents_at": read_at });
            if calls >= FRESHDESK_CALLS {
                return Ok(Step::Partial {
                    batch,
                    cursor: inside(&last_update),
                    wait: 60,
                });
            }
            let id = text(&t["id"]);
            let mut conv: Vec<Value> = vec![];
            // A page holds up to 100 messages; a long ticket has more.
            for n in 1..=5 {
                calls += 1;
                match check(http.get(
                    &format!(
                        "{b}/tickets/{}/conversations?per_page=100&page={n}",
                        encode(&id)
                    ),
                    &h,
                )?)? {
                    Ok(v) => {
                        let got = v.as_array().cloned().unwrap_or_default();
                        let full = got.len() >= 100;
                        conv.extend(got);
                        if !full {
                            break;
                        }
                    }
                    Err(wait) => {
                        return Ok(Step::Partial {
                            batch,
                            cursor: inside(&last_update),
                            wait,
                        });
                    }
                }
            }
            let created = time(&t["created_at"]).unwrap_or_default();
            let mut messages = vec![];
            if let Some(d) = opt_text(&t["description_text"]) {
                messages.push(Message {
                    at: created.clone(),
                    sender: if t["source"].as_i64() == Some(10) {
                        "agent"
                    } else {
                        "customer"
                    }
                    .into(),
                    account: if t["source"].as_i64() == Some(10) {
                        format!("freshdesk:{}", text(&t["responder_id"]))
                    } else {
                        String::new()
                    },
                    text: d,
                });
            }
            for m in conv.iter().filter(|m| m["private"].as_bool() != Some(true)) {
                let incoming = m["incoming"].as_bool().unwrap_or(false);
                messages.push(Message {
                    at: time(&m["created_at"]).unwrap_or_default(),
                    sender: if incoming { "customer" } else { "agent" }.into(),
                    account: if incoming {
                        String::new()
                    } else {
                        format!("freshdesk:{}", text(&m["user_id"]))
                    },
                    text: opt_text(&m["body_text"]).unwrap_or_default(),
                });
            }
            let stats = &t["stats"];
            let req = &t["requester"];
            let status = t["status"].as_i64().unwrap_or(0);
            let updated = time(&t["updated_at"]).unwrap_or_default();
            if let Some(raw) = t["updated_at"].as_str() {
                last_update = Some(raw.to_string());
            }
            let ticket = Ticket {
                source: "freshdesk".into(),
                ext_id: id,
                channel: channel_of(t["source"].as_i64().unwrap_or(0)).into(),
                status: match status {
                    2 => "open",
                    3 => "pending",
                    4 => "resolved",
                    5 => "closed",
                    _ => "other",
                }
                .into(),
                tags: t["tags"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(text)
                    .collect(),
                customer_key: opt_text(&req["email"]).unwrap_or_else(|| text(&t["requester_id"])),
                customer_name: opt_text(&req["name"]),
                customer_email: opt_text(&req["email"]),
                customer_phone: opt_text(&req["mobile"]).or_else(|| opt_text(&req["phone"])),
                first_speaker: if t["source"].as_i64() == Some(10) {
                    "agent"
                } else {
                    "customer"
                }
                .into(),
                start_agent: messages
                    .iter()
                    .find(|m| m.sender == "agent")
                    .map(|m| m.account.clone())
                    .unwrap_or_default(),
                end_agent: opt_text(&t["responder_id"])
                    .map(|r| format!("freshdesk:{r}"))
                    .unwrap_or_default(),
                created_at: created,
                updated_at: updated,
                first_response_at: time(&stats["first_responded_at"]),
                resolved_at: time(&stats["resolved_at"]),
                closed_at: time(&stats["closed_at"]).or_else(|| {
                    if status >= 4 {
                        time(&stats["resolved_at"])
                    } else {
                        None
                    }
                }),
                last_message_at: messages.last().map(|m| m.at.clone()),
                reopens: if stats["reopened_at"].is_null() { 0 } else { 1 },
                subject: text(&t["subject"]),
                body: body_of(&messages),
                ..Default::default()
            };
            batch.tickets.push((ticket, messages));
        }
        let full = list.len() >= PER_PAGE;
        if full && page < MAX_PAGE {
            if calls >= FRESHDESK_CALLS / 2 {
                return Ok(Step::Partial {
                    batch,
                    cursor: json!({ "since": from, "page": page + 1, "last": last_update, "agents_at": read_at }),
                    wait: 60,
                });
            }
            return Ok(Step::Page {
                batch,
                cursor: json!({ "since": from, "page": page + 1, "last": last_update, "agents_at": read_at }),
                done: false,
            });
        }
        // The listing ends here (or at its 300-page limit): continue from the last change seen.
        let next_since = last_update.clone().unwrap_or(from);
        Ok(Step::Page {
            batch,
            cursor: json!({ "since": next_since, "page": 1, "last": last_update, "agents_at": read_at }),
            done: !full,
        })
    }
}
