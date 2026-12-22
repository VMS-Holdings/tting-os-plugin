//! Conversations and orders from CSV files: phone systems' call logs (channel `phone`) and any help desk export.
//! Columns are matched by name; the person can change the match before importing.
use crate::cx::model::{Account, Message, Ticket};
use crate::cx::util::{fmt, norm, parse};
use crate::data::ingest::{Raw, parse_csv};
use chrono::Duration;
use serde_json::{Map, Value, json};

/// Conversations with their messages, and the agent accounts seen in them.
pub type Imported = (Vec<(Ticket, Vec<Message>)>, Vec<Account>);
/// Order id, customer, date, amount and refunded.
pub type OrderRow = (String, String, String, f64, bool);

/// Fields a conversation CSV can fill, with the header names they are matched by (lower case, no spaces).
pub const FIELDS: [(&str, &[&str]); 16] = [
    (
        "id",
        &[
            "id", "ticketid", "callid", "상담id", "통화id", "문의id", "번호",
        ],
    ),
    (
        "created_at",
        &[
            "createdat",
            "created",
            "start",
            "starttime",
            "접수",
            "접수시각",
            "통화시작",
            "시작시각",
            "일시",
            "날짜",
        ],
    ),
    ("channel", &["channel", "채널"]),
    (
        "direction",
        &["direction", "type", "방향", "구분", "수발신"],
    ),
    ("missed", &["missed", "부재", "부재중", "응대여부"]),
    (
        "talk_seconds",
        &[
            "talkseconds",
            "duration",
            "talktime",
            "통화시간",
            "통화시간(초)",
            "통화초",
        ],
    ),
    (
        "work_min",
        &["workmin", "handlingminutes", "처리시간", "처리분"],
    ),
    (
        "first_response_at",
        &["firstresponseat", "firstreply", "첫응답", "첫응답시각"],
    ),
    (
        "closed_at",
        &[
            "closedat",
            "closed",
            "end",
            "endtime",
            "종결",
            "종결시각",
            "통화종료",
        ],
    ),
    (
        "agent",
        &["agent", "assignee", "상담원", "담당자", "상담사"],
    ),
    ("customer", &["customer", "name", "고객", "고객명", "이름"]),
    (
        "phone",
        &["phone", "tel", "mobile", "전화", "전화번호", "연락처"],
    ),
    ("email", &["email", "이메일"]),
    (
        "text",
        &[
            "text",
            "body",
            "transcript",
            "memo",
            "내용",
            "녹취",
            "녹취텍스트",
            "메모",
            "문의내용",
        ],
    ),
    ("csat", &["csat", "satisfaction", "만족도"]),
    ("product", &["product", "상품", "상품명"]),
];

fn key(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect::<String>()
        .to_lowercase()
}

/// Column index of each field, guessed from the header.
pub fn guess(columns: &[String], fields: &[(&str, &[&str])]) -> Map<String, Value> {
    let mut out = Map::new();
    for (f, names) in fields {
        if let Some(i) = columns
            .iter()
            .position(|c| names.contains(&key(c).as_str()))
        {
            out.insert(f.to_string(), json!(columns[i]));
        }
    }
    out
}

fn col(raw: &Raw, map: &Map<String, Value>, field: &str) -> Option<usize> {
    let name = map.get(field)?.as_str()?;
    raw.columns.iter().position(|c| c == name)
}

pub fn read(text: &str) -> Result<Raw, String> {
    parse_csv(text, true)
}

fn yes(s: &str) -> bool {
    matches!(
        key(s).as_str(),
        "1" | "y" | "yes" | "true" | "부재" | "미응답" | "missed" | "o"
    )
}

fn number(s: &str) -> Option<f64> {
    crate::data::util::parse_number(s)
}

/// Rows to conversations. `source` is `phone` or `csv`; phone rows default to the `phone` channel.
pub fn tickets(raw: &Raw, map: &Map<String, Value>, source: &str) -> Result<Imported, String> {
    let at = col(raw, map, "created_at").ok_or("error.need_created_column")?;
    let get = |row: &Vec<String>, f: &str| {
        col(raw, map, f)
            .and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let mut out = vec![];
    let mut accounts: Vec<Account> = vec![];
    for (n, row) in raw.rows.iter().enumerate() {
        let Some(created) = row.get(at).and_then(|s| norm(s)) else {
            continue;
        };
        let ext_id = get(row, "id").unwrap_or_else(|| format!("{created}#{n}"));
        let agent = get(row, "agent");
        let account = agent
            .as_ref()
            .map(|a| format!("{source}:{a}"))
            .unwrap_or_default();
        if let Some(a) = &agent
            && !accounts.iter().any(|x| x.id == account)
        {
            accounts.push(Account {
                id: account.clone(),
                source: source.into(),
                ext_id: a.clone(),
                name: a.clone(),
                kind: "agent".into(),
                ..Default::default()
            });
        }
        let outbound = get(row, "direction").is_some_and(|d| {
            let d = key(&d);
            d.starts_with("out") || d.contains("발신") || d == "ob"
        });
        let missed = get(row, "missed").is_some_and(|m| yes(&m));
        let talk = get(row, "talk_seconds")
            .and_then(|s| number(&s))
            .map(|s| s / 60.0);
        let work = get(row, "work_min").and_then(|s| number(&s)).or(talk);
        let start = parse(&created).unwrap_or_default();
        let closed = get(row, "closed_at")
            .and_then(|s| norm(&s))
            .or_else(|| work.map(|w| fmt(start + Duration::seconds((w * 60.0) as i64))));
        let channel = get(row, "channel")
            .map(|c| channel_name(&c))
            .unwrap_or_else(|| {
                if source == "phone" {
                    "phone".into()
                } else {
                    "other".into()
                }
            });
        let first_response = if missed {
            None
        } else {
            get(row, "first_response_at")
                .and_then(|s| norm(&s))
                .or_else(|| (source == "phone").then(|| created.clone()))
        };
        let text = get(row, "text").unwrap_or_default();
        let messages = split_transcript(&text, &created, &account);
        let phone = get(row, "phone");
        let email = get(row, "email");
        let t = Ticket {
            source: source.into(),
            ext_id,
            channel,
            status: if missed {
                "missed".into()
            } else {
                "closed".into()
            },
            customer_key: phone
                .clone()
                .or_else(|| email.clone())
                .or_else(|| get(row, "customer"))
                .unwrap_or_default(),
            customer_name: get(row, "customer"),
            customer_email: email,
            customer_phone: phone,
            first_speaker: if outbound { "agent" } else { "customer" }.into(),
            start_agent: account.clone(),
            end_agent: account.clone(),
            created_at: created.clone(),
            updated_at: created.clone(),
            first_response_at: first_response,
            closed_at: closed.clone(),
            last_message_at: closed,
            work_min: if missed { None } else { work },
            csat: get(row, "csat").and_then(|s| number(&s)),
            body: crate::cx::connect::channeltalk::body_of(&messages),
            product: get(row, "product").unwrap_or_default(),
            ..Default::default()
        };
        out.push((t, messages));
    }
    if out.is_empty() {
        return Err("error.no_rows".into());
    }
    Ok((out, accounts))
}

pub fn channel_name(s: &str) -> String {
    let k = key(s);
    if k.contains("kakao") || k.contains("카카오") {
        "kakao"
    } else if k.contains("mail") || k.contains("메일") {
        "email"
    } else if k.contains("phone") || k.contains("call") || k.contains("전화") || k.contains("유선")
    {
        "phone"
    } else if k.contains("chat") || k.contains("채팅") || k.contains("채널톡") {
        "chat"
    } else if k.contains("web") || k.contains("게시판") {
        "web"
    } else {
        "other"
    }
    .into()
}

/// `고객: ...` / `상담원: ...` lines (or `customer:` / `agent:`) become messages; other text is one customer message.
pub fn split_transcript(text: &str, at: &str, account: &str) -> Vec<Message> {
    let mut out: Vec<Message> = vec![];
    for line in text.split(['\n', '|']) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (sender, body) = match line.split_once(':') {
            Some((who, rest))
                if ["고객", "customer", "user"].contains(&who.trim().to_lowercase().as_str()) =>
            {
                ("customer", rest)
            }
            Some((who, rest))
                if ["상담원", "상담사", "agent", "manager"]
                    .contains(&who.trim().to_lowercase().as_str()) =>
            {
                ("agent", rest)
            }
            _ => match out.last_mut() {
                Some(last) => {
                    last.text.push(' ');
                    last.text.push_str(line);
                    continue;
                }
                None => ("customer", line),
            },
        };
        out.push(Message {
            at: at.into(),
            sender: sender.into(),
            account: if sender == "agent" {
                account.into()
            } else {
                String::new()
            },
            text: body.trim().into(),
        });
    }
    out
}

pub const ORDER_FIELDS: [(&str, &[&str]); 5] = [
    ("id", &["id", "orderid", "주문번호", "주문id"]),
    (
        "customer",
        &[
            "customer",
            "customerid",
            "email",
            "phone",
            "고객",
            "고객id",
            "이메일",
            "전화번호",
            "회원id",
        ],
    ),
    (
        "at",
        &["at", "date", "orderedat", "주문일", "주문일시", "일시"],
    ),
    (
        "amount",
        &["amount", "total", "price", "금액", "주문금액", "결제금액"],
    ),
    ("refunded", &["refunded", "refund", "환불", "환불여부"]),
];

pub fn orders(raw: &Raw, map: &Map<String, Value>) -> Result<Vec<OrderRow>, String> {
    let (Some(c), Some(a), Some(m)) = (
        col(raw, map, "customer"),
        col(raw, map, "at"),
        col(raw, map, "amount"),
    ) else {
        return Err("error.need_order_columns".into());
    };
    let id = col(raw, map, "id");
    let r = col(raw, map, "refunded");
    let mut out = vec![];
    for (n, row) in raw.rows.iter().enumerate() {
        let (Some(cust), Some(at), Some(amount)) = (
            row.get(c)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            row.get(a).and_then(|s| norm(s)),
            row.get(m).and_then(|s| number(s)),
        ) else {
            continue;
        };
        let oid = id
            .and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("row{n}"));
        out.push((
            oid,
            cust,
            at,
            amount,
            r.and_then(|i| row.get(i))
                .is_some_and(|s| yes(s) || key(s) == "환불"),
        ));
    }
    if out.is_empty() {
        return Err("error.no_rows".into());
    }
    Ok(out)
}
