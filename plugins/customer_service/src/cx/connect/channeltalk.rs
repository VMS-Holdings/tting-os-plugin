//! Channel Talk Open API v5. The chat list has no date or update filter, so each sync reads chats newest first
//! and stops at the newest update time the last finished sync saw. Kakao chats received through Channel Talk
//! come in here with the `kakao` channel.
use super::*;
use crate::cx::model::{Account, Message, Ticket};
use serde_json::json;
use std::collections::HashMap;

pub struct ChannelTalk;

pub const BASE: &str = "https://api.channel.io/open/v5";
const STATES: [&str; 3] = ["closed", "opened", "snoozed"];
pub const PAGE: usize = 100;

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

impl Source for ChannelTalk {
    fn step(
        &self,
        http: &dyn Http,
        c: &Creds,
        cursor: &Value,
        since: NaiveDateTime,
    ) -> Result<Step, String> {
        let h = headers(c);
        let mut accounts = vec![];
        if cursor.is_null() || cursor["state"].as_u64() == Some(0) && cursor["next"].is_null() {
            match check(http.get(&format!("{BASE}/managers?limit=500"), &h)?)? {
                Ok(v) => {
                    for m in v["managers"].as_array().into_iter().flatten() {
                        accounts.push(Account {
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
        }
        let state_idx = cursor["state"].as_u64().unwrap_or(0) as usize;
        let state = STATES[state_idx.min(STATES.len() - 1)];
        let high = cursor["high"].as_str().map(String::from);
        let mut scan_high = cursor["scan_high"].as_str().map(String::from);
        let mut url = format!("{BASE}/user-chats?state={state}&sortOrder=desc&limit={PAGE}");
        if let Some(n) = cursor["next"].as_str() {
            url.push_str(&format!("&since={}", encode(n)));
        }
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
        let since_text = fmt(since);
        let mut batch = Batch {
            accounts,
            ..Default::default()
        };
        let mut reached_end = false;
        for chat in v["userChats"].as_array().into_iter().flatten() {
            let created = time(&chat["createdAt"]).unwrap_or_default();
            let updated = time(&chat["updatedAt"])
                .or_else(|| time(&chat["closedAt"]))
                .or_else(|| time(&chat["openedAt"]))
                .unwrap_or_else(|| created.clone());
            let old = match &high {
                Some(hw) => updated.as_str() <= hw.as_str(),
                None => created.as_str() < since_text.as_str(),
            };
            if old {
                reached_end = true;
                break;
            }
            if scan_high.as_deref().is_none_or(|s| updated.as_str() > s) {
                scan_high = Some(updated.clone());
            }
            let id = text(&chat["id"]);
            let msgs = match check(http.get(
                &format!(
                    "{BASE}/user-chats/{}/messages?sortOrder=asc&limit=200",
                    encode(&id)
                ),
                &h,
            )?)? {
                Ok(m) => m,
                Err(wait) => return Ok(Step::Wait(wait)),
            };
            let messages: Vec<Message> = msgs["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    let body = opt_text(&m["plainText"]).or_else(|| opt_text(&m["message"]))?;
                    let sender = match text(&m["personType"]).as_str() {
                        "user" => "customer",
                        "manager" => "agent",
                        "bot" => "bot",
                        _ => "system",
                    };
                    Some(Message {
                        at: time(&m["createdAt"]).unwrap_or_else(|| created.clone()),
                        sender: sender.into(),
                        account: if sender == "agent" {
                            format!("channeltalk:{}", text(&m["personId"]))
                        } else {
                            String::new()
                        },
                        text: body,
                    })
                })
                .collect();
            let first = messages
                .iter()
                .find(|m| m.sender == "customer" || m.sender == "agent");
            let first_agent = messages.iter().find(|m| m.sender == "agent");
            let last_agent = messages.iter().rev().find(|m| m.sender == "agent");
            let first_customer_at = messages
                .iter()
                .find(|m| m.sender == "customer")
                .map(|m| m.at.clone());
            let user = users.get(&text(&chat["userId"]));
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
                status: text(&chat["state"]),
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
                    time(&chat["closedAt"])
                } else {
                    None
                },
                last_message_at: messages.last().map(|m| m.at.clone()),
                csat,
                csat_comment: opt_text(&chat["profile"]["csatComment"]),
                subject: String::new(),
                body: body_of(&messages),
                ..Default::default()
            };
            batch.tickets.push((t, messages));
        }
        let next = opt_text(&v["next"]).filter(|_| !reached_end);
        let state_done = next.is_none();
        if !state_done {
            return Ok(Step::Page {
                batch,
                cursor: json!({ "state": state_idx, "next": next, "high": high, "scan_high": scan_high }),
                done: false,
            });
        }
        if state_idx + 1 < STATES.len() {
            return Ok(Step::Page {
                batch,
                cursor: json!({ "state": state_idx + 1, "next": null, "high": high, "scan_high": scan_high }),
                done: false,
            });
        }
        let high = match (high, scan_high) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        Ok(Step::Page {
            batch,
            cursor: json!({ "state": 0, "next": null, "high": high, "scan_high": null, "complete": true }),
            done: true,
        })
    }
}

/// What the model reads: each line with who wrote it.
pub fn body_of(messages: &[Message]) -> String {
    let mut out = String::new();
    for m in messages
        .iter()
        .filter(|m| m.sender == "customer" || m.sender == "agent")
    {
        if out.chars().count() > 6000 {
            break;
        }
        out.push_str(if m.sender == "customer" {
            "customer: "
        } else {
            "agent: "
        });
        out.push_str(m.text.trim());
        out.push('\n');
    }
    out
}
