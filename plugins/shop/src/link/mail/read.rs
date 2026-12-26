//! From the bytes of a mail to what a person wrote in it.
use crate::link::{Person, Said};
use crate::util::{clip, stamp};
use chrono::{DateTime, Utc};
use mail_parser::{AddressList, Message, MessageParser, PartKind};

const MAX_TEXT: usize = 100_000;

pub struct Letter {
    pub id: String,
    /// The Message-IDs it answers, oldest first.
    pub answers: Vec<String>,
    pub who: Person,
    pub subject: String,
    pub said: Said,
}

fn header(m: &Message, name: &str) -> Option<String> {
    let v = m.headers().get(name)?.raw_value();
    Some(String::from_utf8_lossy(v).trim().to_lowercase())
}

/// Sent by a program: receipts, newsletters, lists, out-of-office notes, bounces.
pub fn automatic(raw: &[u8]) -> bool {
    let Some(m) = MessageParser::new().parse(raw) else {
        return true;
    };
    let is = |name: &str, of: &[&str]| {
        header(&m, name).is_some_and(|v| of.iter().any(|o| v.starts_with(o)))
    };
    let from = m
        .from()
        .and_then(|l| l.first())
        .and_then(|a| a.address())
        .unwrap_or_default()
        .to_lowercase();
    let name: String = from
        .split('@')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    header(&m, "Auto-Submitted").is_some_and(|v| !v.starts_with("no"))
        || is("Precedence", &["bulk", "list", "junk", "auto"])
        || m.headers().contains("List-Unsubscribe")
        || m.headers().contains("List-Id")
        || ["noreply", "donotreply", "mailerdaemon"]
            .iter()
            .any(|n| name.contains(n))
        || name == "postmaster"
}

fn someone(list: Option<AddressList>, but: &str) -> Option<Person> {
    list?.mailboxes().find_map(|a| {
        let email = a.address()?.trim().to_lowercase();
        (email.contains('@') && email != but).then(|| Person {
            ext_id: email.clone(),
            name: a.name().unwrap_or_default().trim().to_string(),
            email,
            ..Default::default()
        })
    })
}

/// `address`: the mailbox it was read from. `id`: used when the mail has no Message-ID. `None`: nobody to answer.
pub fn letter(raw: &[u8], address: &str, id: &str, at: Option<DateTime<Utc>>) -> Option<Letter> {
    let m = MessageParser::new().parse(raw)?;
    let address = address.trim().to_lowercase();
    let from = someone(m.from(), "")?;
    let answer_to = someone(m.reply_to(), &address);
    // A contact form of the shop's own site writes from the shop and leaves the customer in Reply-To.
    let me = from.email == address && answer_to.is_none();
    let who = if me {
        someone(m.to(), &address)?
    } else {
        let to = answer_to.unwrap_or_else(|| from.clone());
        Person {
            name: if to.name.is_empty() && from.email != address {
                from.name
            } else {
                to.name.clone()
            },
            ..to
        }
    };
    let cut = raw.len() >= super::imap::MAX_MAIL;
    let ids = |l: Option<mail_parser::TextList>| -> Vec<String> {
        l.map(|l| l.iter().map(String::from).collect())
            .unwrap_or_default()
    };
    let mut answers = ids(m.references());
    if answers.is_empty() {
        answers = ids(m.in_reply_to());
    }
    let id = m.message_id().unwrap_or(id).to_string();
    let at = at
        .or_else(|| DateTime::from_timestamp(m.date()?.to_timestamp(), 0))
        .unwrap_or_else(Utc::now);
    Some(Letter {
        answers,
        who,
        subject: m.subject().unwrap_or_default().trim().to_string(),
        said: Said {
            ext_id: id.clone(),
            at: stamp(at),
            me,
            text: words(&m),
            file: m.has_attachments() || cut || m.text_body().any(|p| !p.is_text()),
        },
        id,
    })
}

fn words(m: &Message) -> String {
    let mut all: Vec<String> = m
        .text_body()
        .filter_map(|p| match p.kind() {
            PartKind::Html => p.html_utf8().map(|h| from_html(&h)),
            PartKind::Text => p.text().map(|t| own_words(&t)),
            _ => None,
        })
        .filter(|t| !t.is_empty())
        .collect();
    if all.is_empty() {
        all = m.html_bodies().map(|h| from_html(&h)).collect();
    }
    clip(&all.join("\n\n"), MAX_TEXT)
}

fn from_html(html: &str) -> String {
    let folded = own_words(&mail_parser::html_to_text(&fold_quotes(html)));
    if folded.is_empty() || folded == ">" {
        own_words(&mail_parser::html_to_text(html))
    } else {
        folded
    }
}

/// Each outermost `<blockquote>` becomes one `>` line, the form quotes have in plain text.
fn fold_quotes(html: &str) -> String {
    let low = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let (mut depth, mut kept, mut at) = (0usize, 0, 0);
    while let Some(i) = low[at..].find("blockquote").map(|i| i + at) {
        at = i + "blockquote".len();
        if low[..i].ends_with("</") {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                kept = low[at..].find('>').map_or(low.len(), |e| at + e + 1);
            }
        } else if low[..i].ends_with('<') {
            if depth == 0 {
                out.push_str(&html[kept.min(i - 1)..i - 1]);
                out.push_str("<br>&gt;<br>");
            }
            depth += 1;
        }
    }
    if depth == 0 {
        out.push_str(&html[kept..]);
    }
    out
}

const DIVIDERS: [&str; 14] = [
    "original message",
    "original mail",
    "원본 메시지",
    "원본메시지",
    "원본 메일",
    "원본메일",
    "元のメッセージ",
    "原始邮件",
    "原始郵件",
    "mensaje original",
    "message d'origine",
    "mensagem original",
    "ursprüngliche nachricht",
    "messaggio originale",
];

const FROM: [&str; 10] = [
    "from",
    "보낸 사람",
    "보낸사람",
    "보낸이",
    "差出人",
    "发件人",
    "寄件者",
    "de",
    "von",
    "da",
];

const FIELDS: [&str; 40] = [
    "sent",
    "date",
    "to",
    "cc",
    "subject",
    "보낸 날짜",
    "보낸날짜",
    "보낸 시간",
    "날짜",
    "받는 사람",
    "받는사람",
    "받는이",
    "참조",
    "제목",
    "送信日時",
    "日時",
    "宛先",
    "件名",
    "发送时间",
    "日期",
    "收件人",
    "收件者",
    "抄送",
    "主题",
    "主旨",
    "enviado",
    "enviado el",
    "enviada em",
    "fecha",
    "data",
    "para",
    "asunto",
    "assunto",
    "envoyé",
    "à",
    "objet",
    "gesendet",
    "an",
    "betreff",
    "a",
];

/// `-----Original Message-----` in the languages mail programs write it.
fn divider(line: &str) -> bool {
    let low = line.to_lowercase();
    let inner = low.trim_matches(|c: char| matches!(c, '-' | '_' | '=' | ' '));
    low.starts_with("--") && DIVIDERS.contains(&inner)
}

/// `From: … Sent: … To: … Subject: …`, how Outlook begins the mail it answers.
fn header_block(lines: &[&str]) -> bool {
    let is = |line: &str, of: &[&str]| {
        line.split_once([':', '：'])
            .is_some_and(|(k, _)| of.contains(&k.trim_matches(['*', ' ']).to_lowercase().as_str()))
    };
    is(lines[0], &FROM)
        && lines
            .iter()
            .skip(1)
            .take(6)
            .filter(|l| is(l, &FIELDS))
            .count()
            >= 2
}

/// `On Sat, 26 Dec 2026, Name <a@example.com> wrote:` in the languages mail programs write it.
/// `Some(true)`: it begins with the date.
fn credit(line: &str) -> Option<bool> {
    let l = line.trim().strip_suffix([':', '：'])?;
    let low = l.to_lowercase();
    let wrote = [
        "wrote",
        "님이 작성",
        "> 작성",
        "님이 썼습니다",
        "a écrit",
        "escribió",
        "escreveu",
        "schrieb",
        "ha scritto",
        "写道",
        "寫道",
        "書きました",
    ];
    let digits = l.chars().filter(char::is_ascii_digit).count();
    let dated = digits >= 5
        && (l.starts_with(|c: char| c.is_ascii_digit())
            || ["on ", "am ", "le ", "el ", "em ", "il ", "在"]
                .iter()
                .any(|p| low.starts_with(p)));
    let by = low.trim_end().ends_with('>') && dated || wrote.iter().any(|w| low.contains(w));
    (l.chars().count() < 300 && by && (dated || l.contains('@'))).then_some(dated)
}

/// Lines the credit line at the start of `lines` takes: programs wrap it.
fn credit_lines(lines: &[&str]) -> Option<usize> {
    (1..=lines.len().min(3)).find(|n| {
        let from = |i: usize| credit(&lines[i..*n].join(" "));
        // The line above may be the customer's own last words.
        !lines[..*n].contains(&"")
            && from(0)
                .is_some_and(|dated| (1..*n).all(|i| from(i).is_none_or(|later| dated && !later)))
    })
}

/// The text without the mail it answers. A mail with nothing else is kept whole.
pub fn own_words(text: &str) -> String {
    let text = text
        .replace("\r\n", "\n")
        .replace('\u{a0}', " ")
        .replace(['\u{200b}', '\u{feff}'], "");
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let bare: Vec<&str> = lines.iter().map(|l| l.trim_start()).collect();
    let mut out: Vec<&str> = vec![];
    let mut i = 0;
    while i < lines.len() {
        let begun = out.iter().any(|l| !l.is_empty());
        if begun && (divider(bare[i]) || header_block(&bare[i..])) {
            break;
        }
        if bare[i].starts_with('>') {
            i += 1;
            continue;
        }
        if let Some(n) = credit_lines(&bare[i..]) {
            let after = bare[i + n..].iter().find(|l| !l.is_empty());
            if after.is_none_or(|l| l.starts_with('>')) {
                i += n;
                continue;
            }
            if begun {
                break;
            }
        }
        out.push(lines[i]);
        i += 1;
    }
    let mine = tidy(&out);
    if mine.is_empty() { tidy(&lines) } else { mine }
}

/// At most one empty line in a row, and no rule at the end.
fn tidy(lines: &[&str]) -> String {
    let rule = |l: &str| l.trim().chars().all(|c| matches!(c, '_' | '-'));
    let end = lines.iter().rposition(|l| !rule(l)).map_or(0, |i| i + 1);
    let mut out = String::new();
    for l in &lines[..end] {
        if l.is_empty() && (out.is_empty() || out.ends_with("\n\n")) {
            continue;
        }
        out.push_str(l);
        out.push('\n');
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_the_mail_it_answers() {
        let mine = "네, L 로 바꿔 주세요.\n\n감사합니다";
        for quoted in [
            "2026년 12월 26일 (토) 오후 3:12, 하늘상점 <shop@example.com>님이 작성:\n\n> 언제\n> 보낼까요?",
            "2026. 12. 26. 오후 3:12, 하늘상점 <shop@example.com> 작성:\n\n> 언제 보낼까요?",
            "On Sat, Dec 26, 2026 at 3:12 PM Sky Shop <shop@example.com>\nwrote:\n\n> When?",
            "On Sat, Dec 26, 2026 at 3:12 PM Sky Shop\n<shop@example.com>\nwrote:\n\nWhen?",
            "Am 26.12.2026 um 15:12 schrieb Sky Shop <shop@example.com>:\n> Wann?",
            "2026年12月26日(土) 15:12 空の店 <shop@example.com>:\n> いつ?",
            "空店 <shop@example.com> 于2026年12月26日周六 15:12写道：\n\n> 什么时候?",
            "-----Original Message-----\nFrom: \"하늘상점\" <shop@example.com>\nTo: <buyer@example.com>\n언제?",
            "--------- 원본 메일 ---------\n보낸사람: 하늘상점\n언제?",
            "________________________________\nFrom: Sky Shop <shop@example.com>\nSent: Saturday\nTo: Kim\nSubject: x\n\nWhen?",
            "보낸 사람: 하늘상점 <shop@example.com>\n보낸 날짜: 2026년 12월 26일\n받는 사람: 김하늘\n제목: x\n\n언제?",
        ] {
            assert_eq!(
                own_words(&format!("{mine}\r\n\r\n\r\n{quoted}\n")),
                mine,
                "{quoted}"
            );
        }
    }

    #[test]
    fn keeps_the_line_right_above_the_credit() {
        for credit in [
            "On Sat, Dec 26, 2026 at 3:12 PM Sky <shop@example.com> wrote:",
            "Sky <shop@example.com> wrote:",
        ] {
            let mail = format!("L 이요\n3시에 봬요\n{credit}\n> 색은요?");
            assert_eq!(own_words(&mail), "L 이요\n3시에 봬요");
        }
    }

    #[test]
    fn keeps_what_the_customer_wrote() {
        for t in [
            "3번 주문 언제 와요?\n상품: 머그컵",
            "From: 서울\nTo: 부산\n배송 되나요?",
            "친구가 이렇게 wrote:\n좋아요",
            "- 빨강\n- 파랑",
        ] {
            assert_eq!(own_words(t), t);
        }
        let below = "On Sat, Dec 26, 2026 at 3:12 PM Sky <shop@example.com> wrote:\n> 색은요?\n\n빨강이요\n> 크기는요?\nL 이요";
        assert_eq!(own_words(below), "빨강이요\nL 이요");
        let only = "On Sat, Dec 26, 2026 at 3:12 PM Sky <shop@example.com> wrote:\n> 색은요?";
        assert_eq!(own_words(only), only);
        let forwarded = "-----Original Message-----\nFrom: a\n주문서입니다";
        assert_eq!(own_words(forwarded), forwarded);
    }

    #[test]
    fn turns_html_into_words() {
        let h = "<html><head><style>p{color:red}</style></head><body><p>빨강 &amp; <b>L</b> 이요</p><p>감사합니다&nbsp;</p>\
            <div class=\"gmail_quote\"><div>2026년 12월 26일 (토) 오후 3:12, 하늘 &lt;<a href=\"mailto:shop@example.com\">shop@example.com</a>&gt;님이 작성:<br></div>\
            <blockquote style=\"x\">색은요?<blockquote>더 옛날</blockquote></blockquote></div></body></html>";
        assert_eq!(from_html(h), "빨강 & L 이요\n감사합니다");
        assert_eq!(from_html("<blockquote>질문</blockquote><p>답</p>"), "답");
        assert_eq!(from_html("<BLOCKQUOTE>전부 인용</BLOCKQUOTE>"), "전부 인용");
        assert_eq!(from_html("앞 <blockquote>안 닫힘"), "앞");
    }

    #[test]
    fn knows_mail_nobody_wrote() {
        let of = |h: &str| automatic(format!("{h}\r\n\r\n").as_bytes());
        for h in [
            "From: a@example.com\r\nAuto-Submitted: auto-replied",
            "From: a@example.com\r\nPrecedence: bulk",
            "From: a@example.com\r\nList-Unsubscribe: <https://example.com/u>",
            "From: No Reply <no-reply@example.com>",
            "From: do_not_reply@example.com",
            "From: MAILER-DAEMON@example.com",
        ] {
            assert!(of(h), "{h}");
        }
        for h in [
            "From: a@example.com",
            "From: a@example.com\r\nAuto-Submitted: no",
        ] {
            assert!(!of(h), "{h}");
        }
    }

    #[test]
    fn finds_the_customer() {
        let of = |h: &str| {
            letter(
                format!("{h}\r\n\r\n안녕하세요\r\n").as_bytes(),
                "Shop@example.com",
                "x",
                None,
            )
        };
        let l = of("From: =?utf-8?B?6rmA7ZWY64qY?= <Buyer@example.com>\r\nTo: shop@example.com\r\nMessage-ID: <1@example.com>").unwrap();
        assert_eq!(
            (l.who.name.as_str(), l.who.email.as_str(), l.said.me),
            ("김하늘", "buyer@example.com", false)
        );
        assert_eq!(l.id, "1@example.com");
        let l = of(
            "From: shop@example.com\r\nTo: shop@example.com\r\nReply-To: Kim <buyer@example.com>",
        )
        .unwrap();
        assert_eq!(
            (l.who.name.as_str(), l.said.me, l.id.as_str()),
            ("Kim", false, "x")
        );
        let l = of("From: shop@example.com\r\nTo: Kim <buyer@example.com>").unwrap();
        assert_eq!(
            (l.who.email.as_str(), l.said.me),
            ("buyer@example.com", true)
        );
        assert!(of("From: shop@example.com\r\nTo: shop@example.com").is_none());
    }
}
