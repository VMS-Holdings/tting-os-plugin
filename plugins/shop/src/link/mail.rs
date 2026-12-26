//! A mailbox over IMAP and SMTP with the address and a password: an app password at most providers.
mod imap;
mod read;
mod smtp;
#[cfg(test)]
mod tests;
mod wire;

use crate::link::{Ask, Page, Person};
use crate::net::Fail;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{Days, NaiveDate, Utc};
use imap::Imap;
use serde_json::{Value, json};
use smtp::Smtp;
use std::collections::HashMap;

/// Messages one `pull` looks at, and the bytes it stops after.
const BATCH: usize = 50;
const MAX_BYTES: usize = 40 * 1024 * 1024;
/// Begins the key of a mail without a Message-ID.
const NO_ID: &str = "uid:";

#[derive(Clone, Default)]
pub struct Box_ {
    pub address: String,
    pub password: String,
    /// `imap.example.com` or `imap.example.com:993`.
    pub imap: String,
    /// `smtp.example.com` or `smtp.example.com:465`.
    pub smtp: String,
}

impl std::fmt::Debug for Box_ {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Box_")
            .field("address", &self.address)
            .field("imap", &self.imap)
            .field("smtp", &self.smtp)
            .finish_non_exhaustive()
    }
}

/// Servers of well-known mail providers from the address: `(imap, smtp)`.
/// Outlook.com and Hotmail are left out: they take no password from other programs, only OAuth.
pub fn servers(address: &str) -> Option<(String, String)> {
    let domain = address.trim().rsplit_once('@')?.1.to_lowercase();
    let (imap, smtp) = match domain.as_str() {
        "gmail.com" | "googlemail.com" => ("imap.gmail.com", "smtp.gmail.com"),
        "naver.com" => ("imap.naver.com", "smtp.naver.com"),
        "daum.net" | "hanmail.net" => ("imap.daum.net", "smtp.daum.net"),
        "kakao.com" => ("imap.kakao.com", "smtp.kakao.com"),
        "nate.com" => ("imap.nate.com", "smtp.mail.nate.com"),
        "yahoo.co.jp" => ("imap.mail.yahoo.co.jp", "smtp.mail.yahoo.co.jp"),
        "ymail.com" | "rocketmail.com" | "myyahoo.com" => {
            ("imap.mail.yahoo.com", "smtp.mail.yahoo.com")
        }
        d if d.starts_with("yahoo.") => ("imap.mail.yahoo.com", "smtp.mail.yahoo.com"),
        "icloud.com" | "me.com" | "mac.com" => ("imap.mail.me.com", "smtp.mail.me.com:587"),
        "qq.com" | "foxmail.com" => ("imap.qq.com", "smtp.qq.com"),
        "163.com" => ("imap.163.com", "smtp.163.com"),
        "126.com" => ("imap.126.com", "smtp.126.com"),
        "yeah.net" => ("imap.yeah.net", "smtp.yeah.net"),
        "gmx.net" | "gmx.de" | "gmx.at" | "gmx.ch" => ("imap.gmx.net", "mail.gmx.net"),
        d if d.starts_with("gmx.") => ("imap.gmx.com", "mail.gmx.com"),
        "web.de" => ("imap.web.de", "smtp.web.de"),
        "aol.com" => ("imap.aol.com", "smtp.aol.com"),
        "zoho.com" | "zohomail.com" => ("imap.zoho.com", "smtp.zoho.com"),
        "fastmail.com" => ("imap.fastmail.com", "smtp.fastmail.com"),
        _ => return None,
    };
    Some((imap.into(), smtp.into()))
}

/// Names to sign in with, in the order to try: some providers take only the part before `@`.
fn names<'a>(address: &'a str, host: &str) -> Vec<&'a str> {
    let whole = address.trim();
    let part = whole.split('@').next().unwrap_or(whole);
    let of = |hosts: &[&str]| hosts.iter().any(|h| host.ends_with(h));
    if of(&[".nate.com", ".web.de", ".yahoo.co.jp"]) || host == "imap.mail.me.com" {
        vec![part, whole]
    } else if of(&[".daum.net", ".kakao.com"]) {
        vec![whole, part]
    } else {
        vec![whole]
    }
}

/// Signs in to both servers without reading or sending anything.
pub fn check(b: &Box_) -> Result<String, Fail> {
    sendable(&b.address)?;
    Imap::open(b)?.close();
    Smtp::open(b)?.close();
    Ok(b.address.trim().to_string())
}

/// New messages since the cursor (`Null`: the last 7 days), grouped by thread.
/// Only the inbox is read, and nothing in it is marked as read. Mail sent by programs is left out.
pub fn pull(b: &Box_, cursor: &Value) -> Result<Page, Fail> {
    let mut s = Imap::open(b)?;
    let inbox = s.examine()?;
    let same = cursor["validity"].as_u64() == Some(inbox.validity);
    let kept = |k: &str| same.then(|| &cursor[k]);
    // Stays the day of the first read: old mail moved into the inbox gets new numbers.
    let day = kept("since")
        .and_then(Value::as_str)
        .and_then(|d| d.parse::<NaiveDate>().ok())
        .unwrap_or_else(|| Utc::now().date_naive() - Days::new(7));
    let mut last = kept("uid").and_then(Value::as_u64).unwrap_or(0);
    let start = last;

    let found = s.since(last + 1, day)?;
    let batch = &found[..found.len().min(BATCH)];
    let mut more = found.len() > batch.len();
    let heads = if batch.is_empty() {
        vec![]
    } else {
        s.heads(batch)?
    };
    let mut letters = vec![];
    let mut bytes = 0;
    for &uid in batch {
        if bytes > MAX_BYTES {
            more = true;
            break;
        }
        let head = heads.iter().find(|h| h.uid == uid);
        let wanted = head.filter(|h| {
            let old = h.at.is_some_and(|t| t.date_naive() < day - Days::new(1));
            !old && !read::automatic(&h.raw)
        });
        if let Some(h) = wanted {
            let id = format!("{NO_ID}{}:{uid}", inbox.validity);
            match s.body(uid) {
                Ok(raw) => {
                    let raw = raw.unwrap_or_default();
                    bytes += raw.len();
                    letters.extend(read::letter(&raw, &b.address, &id, h.at));
                }
                // One mail the server cannot give must not stop those after it.
                Err(Fail::Said(_)) => {
                    let mut l = read::letter(&h.raw, &b.address, &id, h.at);
                    if let Some(l) = &mut l {
                        l.said.file = true;
                    }
                    letters.extend(l);
                }
                Err(e) if last == start => return Err(e),
                Err(_) => {
                    more = true;
                    break;
                }
            }
        }
        last = uid;
    }
    s.close();
    if !more {
        last = last.max(inbox.next.saturating_sub(1));
    }
    Ok(Page {
        asks: threads(letters),
        cursor: json!({ "validity": inbox.validity, "uid": last, "since": day }),
        more,
    })
}

/// Mails of one thread together, under the Message-ID the thread began with.
fn threads(letters: Vec<read::Letter>) -> Vec<Ask> {
    let mut root: HashMap<String, String> = HashMap::new();
    let mut asks: Vec<Ask> = vec![];
    for l in letters {
        let begun = l.answers.first().unwrap_or(&l.id);
        let key = root.get(begun).unwrap_or(begun).clone();
        root.insert(l.id, key.clone());
        match asks.iter_mut().find(|a| a.ext_id == key) {
            Some(a) => {
                if !l.said.me {
                    a.who = l.who;
                }
                a.messages.push(l.said);
            }
            None => asks.push(Ask {
                ext_id: key,
                who: l.who,
                subject: l.subject,
                messages: vec![l.said],
                ..Default::default()
            }),
        }
    }
    asks
}

/// An address that can stand in a command and a header as it is.
fn sendable(address: &str) -> Result<&str, Fail> {
    let a = address.trim();
    let fine = a.len() <= 254
        && a.bytes()
            .all(|b| b.is_ascii_graphic() && !b"<>()[],;:\\\"".contains(&b))
        && a.split('@').count() == 2
        && !a.starts_with('@')
        && !a.ends_with('@');
    if fine {
        Ok(a)
    } else {
        Err(Fail::Said("address".into()))
    }
}

/// Header text in lines of at most 75 characters. Everything but plain words is encoded, so no line can be added.
fn header_words(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let s = s.trim();
    let plain = |c: char| c.is_ascii_alphanumeric() || " .-_#:!?'/+".contains(c);
    if s.len() <= 60 && s.chars().all(plain) && !s.contains("=?") {
        return s.to_string();
    }
    let mut words = vec![String::new()];
    for c in s.chars() {
        if words.last().is_some_and(|w| w.len() + c.len_utf8() > 45) {
            words.push(String::new());
        }
        if let Some(w) = words.last_mut() {
            w.push(c);
        }
    }
    let coded: Vec<String> = words
        .iter()
        .map(|w| format!("=?UTF-8?B?{}?=", STANDARD.encode(w)))
        .collect();
    coded.join("\r\n ")
}

/// `Re: ` once, whatever was there.
fn answer_subject(subject: &str) -> String {
    let mut s = subject.trim();
    while let Some(rest) = s
        .get(..2)
        .filter(|p| p.eq_ignore_ascii_case("re"))
        .and_then(|_| s[2..].trim_start().strip_prefix([':', '：']))
    {
        s = rest.trim_start();
    }
    format!("Re: {s}")
}

/// The Message-ID and the whole message.
fn compose(
    from: &str,
    to: &Person,
    subject: &str,
    last: &str,
    text: &str,
) -> Result<(String, String), Fail> {
    let from = sendable(from)?;
    let email = sendable(&to.email)?;
    let host = from.rsplit('@').next().unwrap_or_default();
    let id = format!("{}@{host}", uuid::Uuid::now_v7().simple());
    let to = match header_words(&to.name) {
        n if n.is_empty() => email.to_string(),
        n if n.starts_with("=?") => format!("{n}\r\n <{email}>"),
        n => format!("\"{n}\" <{email}>"),
    };
    let answered: Vec<String> = last
        .split_whitespace()
        .map(|i| i.trim_matches(['<', '>']))
        .filter(|i| {
            !i.is_empty()
                && !i.starts_with(NO_ID)
                && i.bytes()
                    .all(|b| b.is_ascii_graphic() && !b"<>".contains(&b))
        })
        .map(|i| format!("<{i}>"))
        .collect();
    let mut m = format!(
        "Date: {}\r\nFrom: {from}\r\nTo: {to}\r\nSubject: {}\r\nMessage-ID: <{id}>\r\n",
        Utc::now().to_rfc2822(),
        header_words(&answer_subject(subject)),
    );
    if let Some(i) = answered.last() {
        m.push_str(&format!("In-Reply-To: {i}\r\n"));
        m.push_str(&format!("References: {}\r\n", answered.join("\r\n ")));
    }
    m.push_str("MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n");
    m.push_str("Content-Transfer-Encoding: base64\r\n");
    let body = text.trim_end().replace("\r\n", "\n").replace('\n', "\r\n");
    for (i, c) in STANDARD.encode(format!("{body}\r\n")).chars().enumerate() {
        if i % 76 == 0 {
            m.push_str("\r\n");
        }
        m.push(c);
    }
    Ok((id, m))
}

/// Sends a reply in the thread of `ext_id`. `last`: Message-ID it answers. The answer is the new Message-ID.
/// `last` may be several, oldest first and apart by spaces: with the thread's `ext_id` in front, the customer's next
/// mail comes back under the same `ext_id`.
pub fn reply(b: &Box_, to: &Person, subject: &str, last: &str, text: &str) -> Result<String, Fail> {
    let (id, message) = compose(&b.address, to, subject, last, text)?;
    let mut s = Smtp::open(b)?;
    s.send(b.address.trim(), to.email.trim(), &message)?;
    s.close();
    Ok(id)
}
