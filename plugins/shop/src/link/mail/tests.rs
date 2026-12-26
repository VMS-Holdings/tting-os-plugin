use super::*;
use mail_parser::MessageParser;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

const PASSWORD: &str = "pass \"word\" \\ 비밀";

type Log = Arc<Mutex<Vec<String>>>;

#[derive(Clone)]
struct Kept {
    uid: u64,
    at: String,
    raw: String,
}

#[derive(Clone)]
struct Inbox {
    validity: u64,
    mails: Vec<Kept>,
    /// Hangs up when this message is asked for.
    broken: Option<u64>,
    /// Says no when this one is asked for.
    refused: Option<u64>,
    part: String,
}

fn serve(talk: impl Fn(TcpStream, &Log) + Send + Sync + 'static) -> (String, Log) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap().to_string();
    let log = Log::default();
    let (talk, kept) = (Arc::new(talk), log.clone());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let (talk, log) = (talk.clone(), kept.clone());
            std::thread::spawn(move || talk(s, &log));
        }
    });
    (at, log)
}

fn line(r: &mut BufReader<TcpStream>) -> Option<String> {
    let mut l = String::new();
    let n = r.read_line(&mut l).ok()?;
    (n > 0).then(|| l.trim_end().to_string())
}

/// Takes one user name and `PASSWORD`, in quotes or as a literal.
fn imap_server(inbox: Arc<Mutex<Inbox>>) -> (String, Log) {
    serve(move |mut s, log| {
        let mut r = BufReader::new(s.try_clone().unwrap());
        s.write_all(b"* OK ready\r\n").unwrap();
        while let Some(mut l) = line(&mut r) {
            while let Some((head, n)) = l
                .strip_suffix('}')
                .and_then(|h| h.rsplit_once('{'))
                .map(|(h, n)| (h.to_string(), n.parse::<usize>().unwrap()))
            {
                s.write_all(b"+ go on\r\n").unwrap();
                let mut b = vec![0; n];
                r.read_exact(&mut b).unwrap();
                l = format!(
                    "{head}[{}]{}",
                    String::from_utf8(b).unwrap(),
                    line(&mut r).unwrap()
                );
            }
            let (tag, cmd) = l.split_once(' ').unwrap();
            log.lock().unwrap().push(cmd.to_string());
            let inbox = inbox.lock().unwrap().clone();
            let mut out: Vec<u8> = vec![];
            let mut end = "OK done".to_string();
            if cmd.starts_with("LOGIN ") {
                if cmd != format!("LOGIN \"shop@example.com\" [{PASSWORD}]") {
                    end = "NO [AUTHENTICATIONFAILED] Invalid credentials".into();
                }
            } else if cmd == "CAPABILITY" {
                out.extend(b"* CAPABILITY IMAP4rev1 ID IDLE\r\n");
            } else if cmd == "EXAMINE INBOX" {
                let next = inbox.mails.last().map_or(1, |m| m.uid + 1);
                out.extend(
                    format!(
                        "* {} EXISTS\r\n* OK [UIDVALIDITY {}] ok\r\n* OK [UIDNEXT {next}] ok\r\n",
                        inbox.mails.len(),
                        inbox.validity
                    )
                    .bytes(),
                );
                end = "OK [READ-ONLY] done".into();
            } else if let Some(q) = cmd.strip_prefix("UID SEARCH UID ") {
                let from: u64 = q.split(':').next().unwrap().parse().unwrap();
                let day = NaiveDate::parse_from_str(q.rsplit(' ').next().unwrap(), "%d-%b-%Y");
                let day = day.unwrap();
                let last = inbox.mails.last().map_or(0, |m| m.uid);
                let hits: Vec<String> = inbox
                    .mails
                    .iter()
                    .filter(|m| m.uid >= from || m.uid == last)
                    .filter(|m| NaiveDate::parse_from_str(&m.at[..11], "%d-%b-%Y").unwrap() >= day)
                    .map(|m| m.uid.to_string())
                    .collect();
                out.extend(
                    format!("* SEARCH {}\r\n", hits.join(" "))
                        .trim_end()
                        .bytes(),
                );
                out.extend(b"\r\n");
            } else if let Some(q) = cmd.strip_prefix("UID FETCH ") {
                let (set, what) = q.split_once(' ').unwrap();
                for uid in set.split(',').map(|u| u.parse::<u64>().unwrap()) {
                    if what.contains("BODY.PEEK[]") && inbox.broken == Some(uid) {
                        return;
                    }
                    if inbox.refused == Some(uid) && what.contains(&inbox.part) {
                        end = "NO [SERVERBUG] cannot read it".into();
                        break;
                    }
                    let Some(m) = inbox.mails.iter().find(|m| m.uid == uid) else {
                        continue;
                    };
                    let (name, data) = if what.contains("HEADER") {
                        let end = m.raw.find("\r\n\r\n").unwrap() + 4;
                        ("BODY[HEADER]", &m.raw[..end])
                    } else {
                        ("BODY[]<0>", m.raw.as_str())
                    };
                    // The number after the literal: servers choose the order.
                    out.extend(
                        format!(
                            "* 1 FETCH (INTERNALDATE \"{}\" {name} {{{}}}\r\n{data} UID {uid})\r\n",
                            m.at,
                            data.len()
                        )
                        .bytes(),
                    );
                }
            }
            out.extend(format!("{tag} {end}\r\n").bytes());
            if s.write_all(&out).is_err() || cmd == "LOGOUT" {
                return;
            }
        }
    })
}

/// `way`: the AUTH line it offers.
fn smtp_server(way: &'static str) -> (String, Log) {
    serve(move |mut s, log| {
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut say = move |t: &str| s.write_all(format!("{t}\r\n").as_bytes()).unwrap();
        let word = |b: String| String::from_utf8(STANDARD.decode(b).unwrap()).unwrap();
        say("220 ready");
        while let Some(l) = line(&mut r) {
            log.lock().unwrap().push(l.clone());
            if l.starts_with("EHLO") {
                say(&format!("250-hello\r\n250-SIZE 1000\r\n250 {way}"));
            } else if let Some(p) = l.strip_prefix("AUTH PLAIN ") {
                let ok = word(p.into()) == format!("\0shop@example.com\0{PASSWORD}");
                say(if ok { "235 ok" } else { "535 5.7.8 wrong" });
            } else if l == "AUTH LOGIN" {
                say("334 VXNlcm5hbWU6");
                let name = word(line(&mut r).unwrap());
                say("334 UGFzc3dvcmQ6");
                let ok = (name.as_str(), word(line(&mut r).unwrap()).as_str())
                    == ("shop@example.com", PASSWORD);
                say(if ok { "235 ok" } else { "535 5.7.8 wrong" });
            } else if l.starts_with("RCPT TO:<nobody@") {
                say("550-5.1.1 no such user\r\n550 5.1.1 check the address");
            } else if l == "DATA" {
                say("354 go on");
                let mut data = String::new();
                while let Some(l) = line(&mut r).filter(|l| l != ".") {
                    data.push_str(&l);
                    data.push_str("\r\n");
                }
                log.lock().unwrap().push(data);
                say("250 queued");
            } else if l == "QUIT" {
                return say("221 bye");
            } else {
                say("250 ok");
            }
        }
    })
}

fn days_ago(n: i64) -> String {
    (Utc::now() - chrono::Duration::days(n))
        .format("%d-%b-%Y %H:%M:%S +0000")
        .to_string()
}

fn mail(uid: u64, days: i64, headers: &str, body: &str) -> Kept {
    Kept {
        uid,
        at: days_ago(days),
        raw: format!(
            "Message-ID: <{uid}@example.com>\r\nTo: shop@example.com\r\n{headers}\r\n\r\n{body}\r\n"
        ),
    }
}

fn shop(imap: &str, smtp: &str) -> Box_ {
    Box_ {
        address: "shop@example.com".into(),
        password: PASSWORD.into(),
        imap: imap.into(),
        smtp: smtp.into(),
    }
}

fn inbox(mails: Vec<Kept>) -> Arc<Mutex<Inbox>> {
    Arc::new(Mutex::new(Inbox {
        validity: 77,
        mails,
        broken: None,
        refused: None,
        part: "BODY.PEEK[]".into(),
    }))
}

#[test]
fn check_signs_in_to_both() {
    let (imap, said) = imap_server(inbox(vec![]));
    for way in ["AUTH LOGIN PLAIN", "AUTH LOGIN", "AUTH=PLAIN"] {
        let (smtp, _) = smtp_server(way);
        assert_eq!(
            check(&shop(&imap, &smtp)).as_deref(),
            Ok("shop@example.com"),
            "{way}"
        );
        let wrong = Box_ {
            password: "wrong".into(),
            ..shop(&imap, &smtp)
        };
        assert_eq!(check(&wrong), Err(Fail::Auth));
        assert_eq!(Smtp::open(&wrong).err(), Some(Fail::Auth), "{way}");
    }
    let said = said.lock().unwrap();
    assert!(said.iter().any(|l| l.starts_with("ID (")));
    assert!(!said.iter().any(|l| l.starts_with("EXAMINE")));
}

#[test]
fn says_what_is_wrong_with_a_server() {
    let (imap, _) = imap_server(inbox(vec![]));
    let of = |imap: &str| check(&shop(imap, "127.0.0.1:1"));
    assert_eq!(of(&imap), Err(Fail::Network));
    assert_eq!(of("127.0.0.1:1"), Err(Fail::Network));
    for bad in ["", "imap example.com", "imap.example.com:x", "a@b:993"] {
        assert_eq!(of(bad), Err(Fail::Said("server".into())), "{bad}");
    }
    // Any other name is met with TLS, and this server has none.
    let port = imap.rsplit(':').next().unwrap();
    assert_eq!(
        of(&format!("localhost:{port}")),
        Err(Fail::Said("tls".into()))
    );
}

#[test]
fn reads_new_mail_by_thread() {
    let box_ = inbox(vec![
        mail(3, 30, "From: old@example.com\r\nSubject: old", "옛날"),
        mail(
            5,
            2,
            "From: Kim <kim@example.com>\r\nSubject: =?utf-8?B?66y47J2Y?=",
            "언제 와요?",
        ),
        mail(
            6,
            2,
            "From: news@example.com\r\nList-Unsubscribe: <https://example.com>",
            "세일",
        ),
        mail(
            7,
            1,
            "From: shop@example.com\r\nTo: Kim <kim@example.com>\r\nReferences: <5@example.com>\r\nSubject: Re: x",
            "내일 도착해요",
        ),
        mail(
            8,
            1,
            "From: Kim <kim@example.com>\r\nIn-Reply-To: <7@example.com>\r\nSubject: Re: x",
            "고마워요\r\n\r\n2026년 12월 26일 (토) 오후 3:12, 하늘 <shop@example.com>님이 작성:\r\n> 내일 도착해요",
        ),
        mail(
            9,
            0,
            "From: Lee <lee@example.com>\r\nSubject: photo\r\nContent-Type: multipart/mixed; boundary=b",
            "--b\r\nContent-Type: text/html; charset=euc-kr\r\nContent-Transfer-Encoding: base64\r\n\r\nPHA+sPi52jwvcD4=\r\n--b\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=a.png\r\n\r\nx\r\n--b--",
        ),
    ]);
    // The recipient of the shop's own mail is the customer.
    {
        let mail = &mut box_.lock().unwrap().mails[3];
        mail.raw = mail.raw.replace("To: shop@example.com\r\n", "");
    }
    let (imap, said) = imap_server(box_.clone());
    let b = shop(&imap, "");
    let p = pull(&b, &Value::Null).unwrap();
    assert!(!p.more);
    assert_eq!(p.asks.len(), 2);
    let a = &p.asks[0];
    assert_eq!(
        (a.ext_id.as_str(), a.subject.as_str(), a.who.email.as_str()),
        ("5@example.com", "문의", "kim@example.com")
    );
    let got: Vec<(&str, bool, &str)> = a
        .messages
        .iter()
        .map(|m| (m.ext_id.as_str(), m.me, m.text.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("5@example.com", false, "언제 와요?"),
            ("7@example.com", true, "내일 도착해요"),
            ("8@example.com", false, "고마워요")
        ]
    );
    let photo = &p.asks[1].messages[0];
    assert_eq!((photo.text.as_str(), photo.file), ("공박", true));

    {
        let said = said.lock().unwrap();
        assert!(said.iter().all(|l| !l.contains("SELECT")));
        assert!(
            said.iter()
                .filter(|l| l.contains("BODY"))
                .all(|l| l.contains("BODY.PEEK"))
        );
        assert!(!said.iter().any(|l| l.starts_with("UID FETCH 6 ")));
    }
    assert!(pull(&b, &p.cursor).unwrap().asks.is_empty());

    box_.lock().unwrap().mails.extend([
        mail(12, 0, "From: kim@example.com", "추가 질문"),
        mail(13, 90, "From: kim@example.com", "옮겨 온 옛 메일"),
    ]);
    let p = pull(&b, &p.cursor).unwrap();
    assert_eq!(p.asks.len(), 1);
    assert_eq!(p.asks[0].ext_id, "12@example.com");

    // The numbers mean nothing after the mailbox was made again.
    let mut again = box_.lock().unwrap();
    again.validity = 78;
    again.mails = vec![mail(1, 0, "From: kim@example.com", "새 번호")];
    drop(again);
    assert_eq!(pull(&b, &p.cursor).unwrap().asks.len(), 1);
}

#[test]
fn an_empty_inbox_does_not_bring_old_mail_later() {
    let box_ = inbox(vec![mail(40, 60, "From: kim@example.com", "옛날")]);
    let (imap, _) = imap_server(box_.clone());
    let b = shop(&imap, "");
    let p = pull(&b, &Value::Null).unwrap();
    assert!(p.asks.is_empty() && !p.more);
    assert_eq!(p.cursor["uid"], 40);
}

#[test]
fn reads_fifty_at_a_time_and_goes_on_after_a_break() {
    let mails = (1..=70)
        .map(|n| mail(n, 1, "From: kim@example.com", "x"))
        .collect();
    let box_ = inbox(mails);
    box_.lock().unwrap().broken = Some(60);
    let (imap, _) = imap_server(box_.clone());
    let b = shop(&imap, "");
    let p = pull(&b, &Value::Null).unwrap();
    assert!(p.more && p.asks.len() == 50);
    let p = pull(&b, &p.cursor).unwrap();
    assert!(p.more && p.asks.len() == 9);
    assert_eq!(pull(&b, &p.cursor).unwrap_err(), Fail::Network);
    box_.lock().unwrap().broken = None;
    let p = pull(&b, &p.cursor).unwrap();
    assert!(!p.more && p.asks.len() == 11);
}

#[test]
fn a_mail_the_server_cannot_give_does_not_stop_the_rest() {
    let box_ = inbox(vec![
        mail(1, 1, "From: kim@example.com\r\nSubject: 1", "x"),
        mail(2, 1, "From: lee@example.com\r\nSubject: 2", "y"),
    ]);
    box_.lock().unwrap().refused = Some(1);
    let (imap, _) = imap_server(box_.clone());
    let b = shop(&imap, "");
    let p = pull(&b, &Value::Null).unwrap();
    assert!(!p.more && p.asks.len() == 2);
    let first = &p.asks[0];
    assert_eq!(
        (first.subject.as_str(), first.who.email.as_str()),
        ("1", "kim@example.com")
    );
    assert!(first.messages[0].file && first.messages[0].text.is_empty());
    assert_eq!(p.asks[1].messages[0].text, "y");

    // Without the headers nothing is known, so the place is kept.
    box_.lock().unwrap().part = "HEADER".into();
    assert_eq!(
        pull(&b, &Value::Null).unwrap_err(),
        Fail::Said("[SERVERBUG] cannot read it".into())
    );
}

#[test]
fn reply_goes_out_in_the_thread() {
    let (smtp, said) = smtp_server("AUTH PLAIN");
    let b = shop("", &smtp);
    let to = Person {
        name: "김하늘, \"단골\"".into(),
        email: "kim@example.com".into(),
        ..Default::default()
    };
    let text = "내일 도착해요.\n.\n감사합니다";
    let id = reply(
        &b,
        &to,
        "RE: re : 문의\r\nBcc: other@example.com",
        "5@example.com <8@example.com>",
        text,
    )
    .unwrap();
    assert!(id.ends_with("@example.com") && !id.contains('<'));
    let said = said.lock().unwrap();
    assert!(said.contains(&"MAIL FROM:<shop@example.com>".to_string()));
    let raw = said.iter().find(|l| l.contains("Message-ID")).unwrap();
    assert!(raw.lines().all(|l| l.len() <= 78), "{raw}");
    let m = MessageParser::new().parse(raw.as_bytes()).unwrap();
    assert_eq!(m.subject(), Some("Re: 문의  Bcc: other@example.com"));
    assert!(m.bcc().is_none());
    assert_eq!(m.message_id(), Some(id.as_str()));
    assert_eq!(
        m.in_reply_to().unwrap().iter().collect::<Vec<_>>(),
        ["8@example.com"]
    );
    assert_eq!(
        m.references().unwrap().iter().collect::<Vec<_>>(),
        ["5@example.com", "8@example.com"]
    );
    let kim = m.to().unwrap().first().unwrap();
    assert_eq!(
        (kim.name(), kim.address()),
        (Some("김하늘, \"단골\""), Some("kim@example.com"))
    );
    assert_eq!(
        m.body_text(0).unwrap().trim_end(),
        text.replace('\n', "\r\n")
    );
}

#[test]
fn reply_refuses_what_it_cannot_send() {
    let (smtp, _) = smtp_server("AUTH PLAIN");
    let b = shop("", &smtp);
    let to = |email: &str| Person {
        email: email.into(),
        ..Default::default()
    };
    for bad in [
        "",
        "kim",
        "kim@example.com\r\nRCPT TO:<x@example.com>",
        "a b@example.com",
        "<a@example.com>",
        "a@b@example.com",
    ] {
        assert_eq!(
            reply(&b, &to(bad), "x", "", "x"),
            Err(Fail::Said("address".into())),
            "{bad}"
        );
    }
    assert_eq!(
        reply(&b, &to("nobody@example.com"), "x", "", "x"),
        Err(Fail::Said(
            "550 5.1.1 no such user 5.1.1 check the address".into()
        ))
    );
}

#[test]
fn subjects_and_servers() {
    for (s, want) in [
        ("문의", "Re: 문의"),
        ("Re: 문의", "Re: 문의"),
        ("re:RE : 문의", "Re: 문의"),
        ("Refund", "Re: Refund"),
        ("", "Re: "),
    ] {
        assert_eq!(answer_subject(s), want);
    }
    let of = |domain: &str| servers(&format!("a@{domain}")).map(|(i, s)| format!("{i} {s}"));
    assert_eq!(
        of("Naver.com").as_deref(),
        Some("imap.naver.com smtp.naver.com")
    );
    assert_eq!(
        of("yahoo.co.uk").as_deref(),
        Some("imap.mail.yahoo.com smtp.mail.yahoo.com")
    );
    for domain in ["outlook.com", "hotmail.com", "example.com"] {
        assert_eq!(of(domain), None);
    }
    assert_eq!(servers("naver.com"), None);
    let of = |host: &str| names("a@example.com", host);
    assert_eq!(of("imap.nate.com"), ["a", "a@example.com"]);
    assert_eq!(of("imap.daum.net"), ["a@example.com", "a"]);
    assert_eq!(of("imap.example.com"), ["a@example.com"]);
    assert!(!format!("{:?}", shop("", "")).contains("pass"));
}
