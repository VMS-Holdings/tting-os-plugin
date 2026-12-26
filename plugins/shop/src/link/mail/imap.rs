//! The part of IMAP (RFC 3501) that reads an inbox without changing it.
use super::wire::{Wire, split};
use super::{Box_, names};
use crate::net::Fail;
use crate::util::clip;
use chrono::{DateTime, NaiveDate, Utc};

/// Bytes read of one message.
pub const MAX_MAIL: usize = 10 * 1024 * 1024;
const MAX_LITERAL: usize = 32 * 1024 * 1024;

/// One answer of the server: its text, and the literals that were in it.
#[derive(Default)]
struct Answer {
    text: String,
    literals: Vec<Vec<u8>>,
}

struct Done {
    ok: bool,
    /// The words after `OK`, `NO` or `BAD`.
    text: String,
    answers: Vec<Answer>,
}

impl Done {
    fn good(self) -> Result<Self, Fail> {
        if self.ok {
            Ok(self)
        } else {
            Err(Fail::Said(clip(&self.text, 300)))
        }
    }
}

pub struct Imap {
    wire: Wire,
    tag: u32,
}

pub struct Inbox {
    /// Message numbers are good only while this stays the same.
    pub validity: u64,
    /// The number the next message gets.
    pub next: u64,
}

pub struct Mail {
    pub uid: u64,
    /// When it arrived.
    pub at: Option<DateTime<Utc>>,
    pub raw: Vec<u8>,
}

/// The number after `key`, a word of its own in `text`.
fn number(text: &str, key: &str) -> Option<u64> {
    let mut words = text
        .split([' ', '(', ')', '[', ']'])
        .filter(|w| !w.is_empty());
    words.find(|w| w.eq_ignore_ascii_case(key))?;
    words.next()?.parse().ok()
}

fn arrived(text: &str) -> Option<DateTime<Utc>> {
    let at = text.to_ascii_uppercase().find("INTERNALDATE \"")? + 14;
    let day = text[at..].split('"').next()?;
    DateTime::parse_from_str(day.trim(), "%d-%b-%Y %H:%M:%S %z")
        .ok()
        .map(|t| t.to_utc())
}

impl Imap {
    /// Connects and signs in.
    pub fn open(b: &Box_) -> Result<Self, Fail> {
        let (host, port) = split(&b.imap, 993)?;
        let mut s = Imap {
            wire: Wire::open(&host, port, false)?,
            tag: 0,
        };
        let hello = s.answer()?.text;
        if !hello.to_ascii_uppercase().starts_with("* OK") {
            return Err(Fail::Said(clip(hello.trim_start_matches("* "), 300)));
        }
        let mut refused = Fail::Auth;
        let mut first = true;
        let signed = names(&b.address, &host).into_iter().any(|name| {
            let r = s.login(name, &b.password);
            if let Err(e) = &r
                && first
            {
                refused = e.clone();
            }
            first = false;
            r.is_ok()
        });
        if !signed {
            return Err(refused);
        }
        let can = s.run("CAPABILITY", &[])?.answers;
        if can.iter().any(|a| {
            a.text
                .split(' ')
                .any(|word| word.eq_ignore_ascii_case("ID"))
        }) {
            // NetEase (163.com, 126.com, yeah.net) opens no mailbox for a program that does not say its name.
            s.run("ID (\"name\" \"IMAP client\" \"version\" \"1.0\")", &[])?;
        }
        Ok(s)
    }

    fn answer(&mut self) -> Result<Answer, Fail> {
        let mut a = Answer::default();
        loop {
            let line = self.wire.line()?;
            let text = String::from_utf8_lossy(&line);
            a.text.push_str(&text);
            let size = text
                .strip_suffix('}')
                .and_then(|t| t.rsplit_once('{'))
                .and_then(|(_, n)| n.parse::<usize>().ok());
            match size {
                None => return Ok(a),
                Some(n) if n > MAX_LITERAL => return Err(Fail::Bad),
                Some(n) => a.literals.push(self.wire.exact(n)?),
            }
        }
    }

    /// Runs a command to its end. `args` follow it as strings, quoted or as literals.
    fn run(&mut self, command: &str, args: &[&str]) -> Result<Done, Fail> {
        self.tag += 1;
        let tag = format!("a{}", self.tag);
        let mut answers = vec![];
        let mut out = format!("{tag} {command}").into_bytes();
        for arg in args {
            if arg.bytes().all(|b| (b' '..=b'~').contains(&b)) {
                let quoted = arg.replace('\\', "\\\\").replace('"', "\\\"");
                out.extend(format!(" \"{quoted}\"").bytes());
                continue;
            }
            out.extend(format!(" {{{}}}\r\n", arg.len()).bytes());
            self.wire.send(&out)?;
            loop {
                let a = self.answer()?;
                if a.text.starts_with('+') {
                    break;
                }
                if let Some(done) = finish(&a.text, &tag) {
                    return Ok(done);
                }
            }
            out = arg.as_bytes().to_vec();
        }
        out.extend(b"\r\n");
        self.wire.send(&out)?;
        loop {
            let a = self.answer()?;
            if let Some(done) = finish(&a.text, &tag) {
                return Ok(Done { answers, ..done });
            }
            answers.push(a);
        }
    }

    fn login(&mut self, name: &str, password: &str) -> Result<(), Fail> {
        if password.is_empty() || password.contains(['\r', '\n', '\0']) {
            return Err(Fail::Auth);
        }
        let done = self.run("LOGIN", &[name, password])?;
        let text = done.text.to_ascii_uppercase();
        // RFC 5530: these say nothing about the password.
        let busy = [
            "[UNAVAILABLE]",
            "[INUSE]",
            "[LIMIT]",
            "[SERVERBUG]",
            "TOO MANY",
        ];
        match done.ok {
            true => Ok(()),
            false if busy.iter().any(|b| text.contains(b)) => done.good().map(|_| ()),
            false => Err(Fail::Auth),
        }
    }

    /// Opens the inbox read-only.
    pub fn examine(&mut self) -> Result<Inbox, Fail> {
        let done = self.run("EXAMINE INBOX", &[])?.good()?;
        let find = |key: &str| done.answers.iter().find_map(|a| number(&a.text, key));
        let next = match find("UIDNEXT") {
            Some(n) => n,
            None => self.search("UID *")?.last().map_or(1, |n| n + 1),
        };
        Ok(Inbox {
            validity: find("UIDVALIDITY").unwrap_or(0),
            next,
        })
    }

    fn search(&mut self, what: &str) -> Result<Vec<u64>, Fail> {
        let done = self.run(&format!("UID SEARCH {what}"), &[])?.good()?;
        let mut found: Vec<u64> = done
            .answers
            .iter()
            .filter(|a| a.text.to_ascii_uppercase().starts_with("* SEARCH"))
            .flat_map(|a| a.text.split(' ').skip(2).filter_map(|n| n.parse().ok()))
            .collect();
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }

    /// Numbers of the messages from `from` on that arrived on `day` or later.
    pub fn since(&mut self, from: u64, day: NaiveDate) -> Result<Vec<u64>, Fail> {
        let what = format!("UID {from}:* SINCE {}", day.format("%-d-%b-%Y"));
        let mut found = self.search(&what)?;
        // `n:*` always has the last message, even one before `n`.
        found.retain(|n| *n >= from);
        Ok(found)
    }

    fn fetch(&mut self, uids: &[u64], what: &str) -> Result<Vec<Mail>, Fail> {
        let set: Vec<String> = uids.iter().map(u64::to_string).collect();
        let done = self
            .run(&format!("UID FETCH {} ({what})", set.join(",")), &[])?
            .good()?;
        Ok(done
            .answers
            .into_iter()
            .filter_map(|mut a| {
                Some(Mail {
                    uid: number(&a.text, "UID")?,
                    at: arrived(&a.text),
                    raw: a.literals.pop()?,
                })
            })
            .collect())
    }

    pub fn heads(&mut self, uids: &[u64]) -> Result<Vec<Mail>, Fail> {
        self.fetch(uids, "UID INTERNALDATE BODY.PEEK[HEADER]")
    }

    /// The first `MAX_MAIL` bytes of a message. `None`: it is not there any more.
    pub fn body(&mut self, uid: u64) -> Result<Option<Vec<u8>>, Fail> {
        let what = format!("UID BODY.PEEK[]<0.{MAX_MAIL}>");
        let found = self.fetch(&[uid], &what)?;
        Ok(found.into_iter().find(|m| m.uid == uid).map(|m| m.raw))
    }

    pub fn close(mut self) {
        let _ = self.wire.send(b"bye LOGOUT\r\n");
    }
}

fn finish(line: &str, tag: &str) -> Option<Done> {
    let rest = line.strip_prefix(tag)?.strip_prefix(' ')?;
    let (status, text) = rest.split_once(' ').unwrap_or((rest, ""));
    Some(Done {
        ok: status.eq_ignore_ascii_case("OK"),
        text: text.to_string(),
        answers: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_parts_of_answers() {
        let t = "* 3 FETCH (INTERNALDATE \" 7-Dec-2026 09:05:00 +0900\" BODY[HEADER] {2} UID 41)";
        assert_eq!(number(t, "UID"), Some(41));
        assert_eq!(
            arrived(t).unwrap().to_rfc3339(),
            "2026-12-07T00:05:00+00:00"
        );
        assert_eq!(number("* OK [UIDVALIDITY 99] ok", "UIDVALIDITY"), Some(99));
        assert_eq!(number("* 3 FETCH (FLAGS (\\Seen))", "UID"), None);
    }
}
