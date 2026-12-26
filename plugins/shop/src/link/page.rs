use crate::link::{Found, FoundOption};
use crate::net::{Fail, Http, Req, Resp, json};
use crate::util::{clip, number};
use serde_json::Value;
use url::Url;

/// `Fail::Said` of a page that asked for a robot check or refused programs. It is not worked around.
pub const CAPTCHA: &str = "captcha";
/// `Fail::Said` of a page that is only shown after signing in.
pub const LOGIN: &str = "login";

const AGENT: &str = "Mozilla/5.0 (compatible; tting-task-manager)";
const MAX_IMAGES: usize = 20;
const MAX_NAME: usize = 300;

/// Reads a public product page: name, price, options, images, sold out.
/// `price` is 0 when the page does not carry one, as on AliExpress.
pub fn read(http: &dyn Http, url: &str) -> Result<Found, Fail> {
    let (url, site, no) = address(url)?;
    let r = http.send(ask(
        &url,
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
    ))?;
    let html = decode(&r);
    if !(200..300).contains(&r.status) {
        return Err(refused(r, &html));
    }
    let doc = Doc::new(&url, &html);
    let mut f = match site {
        Site::Alibaba => alibaba(&doc),
        Site::Amazon => amazon(&doc),
        Site::AliExpress => aliexpress(&doc)?,
        Site::Other => generic(&doc),
    };
    if html.contains("Shopify.shop")
        && let Some(at) = shopify_address(&url)
    {
        f = shopify(http, &at, &doc, f)?;
    }
    let Some(mut f) = f.filter(|f| !f.name.is_empty()) else {
        return Err(match wall(&html) {
            Some(w) => Fail::Said(w.into()),
            None if site == Site::Alibaba && doc.title.starts_with("404") => Fail::Gone,
            None => Fail::Bad,
        });
    };
    f.no = no
        .or_else(|| Some(f.no.clone()).filter(|n| !n.is_empty()))
        .unwrap_or_else(|| number_in(&url));
    f.url = url.to_string();
    f.moq = f.moq.max(1);
    if !f.options.is_empty() && f.options.iter().all(|o| o.stock == Some(0)) {
        f.sold_out = true;
    }
    Ok(f)
}

fn ask(url: &Url, accept: &str) -> Req {
    Req::get(url.as_str())
        .public()
        .header("User-Agent", AGENT)
        .header("Accept", accept)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Accept-Encoding", "identity")
}

fn refused(r: Resp, html: &str) -> Fail {
    match r.status {
        404 | 410 => Fail::Gone,
        401 => Fail::Said(LOGIN.into()),
        403 => Fail::Said(wall(html).unwrap_or(CAPTCHA).into()),
        _ => match wall(html) {
            Some(w) => Fail::Said(w.into()),
            None => json(r).err().unwrap_or(Fail::Bad),
        },
    }
}

/// Only asked when no product was found: ordinary product pages load captcha scripts too.
fn wall(html: &str) -> Option<&'static str> {
    let has = |marks: &[&str]| marks.iter().any(|m| html.contains(m));
    if has(&[
        "\"action\": \"login\"",
        "\"action\":\"login\"",
        "action=\"/password\"",
    ]) {
        return Some(LOGIN);
    }
    if has(&[
        "_____tmd_____",
        "x5secdata",
        "/errors/validateCaptcha",
        "_cf_chl_opt",
        "cf-error-details",
        "captcha-delivery.com",
        "px-captcha",
        "_Incapsula_Resource",
        "geetest",
    ]) {
        return Some(CAPTCHA);
    }
    has(&[
        "login.taobao.com/member/login",
        "login.1688.com/member",
        "login.tmall.com",
    ])
    .then_some(LOGIN)
}

#[derive(Clone, Copy, PartialEq)]
enum Site {
    /// 1688
    Alibaba,
    AliExpress,
    Amazon,
    Other,
}

/// The address to read, whose page it is and the product number it carries.
fn address(url: &str) -> Result<(Url, Site, Option<String>), Fail> {
    let mut u = Url::parse(url.trim()).map_err(|_| Fail::Bad)?;
    let plain =
        matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none();
    let Some(host) = u.host_str().filter(|_| plain).map(str::to_lowercase) else {
        return Err(Fail::Bad);
    };
    u.set_fragment(None);
    let under = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    let brand = |d: &str| host.starts_with(d) || host.contains(&format!(".{d}"));
    let query = |k: &str| {
        u.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
    };
    let digits =
        |s: Option<String>| s.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    let parts: Vec<&str> = u.path().split('/').filter(|p| !p.is_empty()).collect();
    let last = parts
        .last()
        .map(|p| p.trim_end_matches(".html").to_string());
    let (site, no, clean) = if under("1688.com") {
        let no =
            digits(last.filter(|_| parts.contains(&"offer"))).or_else(|| digits(query("offerId")));
        let at = no
            .as_ref()
            .map(|n| format!("https://detail.1688.com/offer/{n}.html"));
        (Site::Alibaba, no, at)
    } else if brand("aliexpress.") {
        let no = digits(last);
        let at = no.as_ref().map(|n| format!("https://{host}/item/{n}.html"));
        (Site::AliExpress, no, at)
    } else if brand("amazon.") {
        let after = |k: &str| {
            parts
                .iter()
                .position(|p| *p == k)
                .and_then(|i| parts.get(i + 1))
        };
        let no = after("dp")
            .or_else(|| after("product"))
            .or_else(|| after("d"))
            .filter(|a| a.len() == 10 && a.bytes().all(|b| b.is_ascii_alphanumeric()))
            .map(|a| a.to_uppercase());
        let at = no.as_ref().map(|n| format!("https://{host}/dp/{n}"));
        (Site::Amazon, no, at)
    } else if under("taobao.com") || under("tmall.com") {
        (Site::Other, digits(query("id")), None)
    } else {
        (Site::Other, None, None)
    };
    if let Some(at) = clean.and_then(|a| Url::parse(&a).ok()) {
        u = at;
    }
    Ok((u, site, no))
}

/// The product number of an address when neither the site nor the page gives one.
fn number_in(u: &Url) -> String {
    const NAMES: [&str; 12] = [
        "product_no",
        "goodsno",
        "goods_no",
        "itemno",
        "prdno",
        "productid",
        "product_id",
        "goodscode",
        "branduid",
        "it_id",
        "id",
        "no",
    ];
    let found = u
        .query_pairs()
        .find(|(k, v)| NAMES.contains(&k.to_lowercase().as_str()) && !v.is_empty())
        .map(|(_, v)| v.into_owned());
    let last = || {
        let p = u
            .path()
            .split('/')
            .rfind(|p| !p.is_empty())
            .unwrap_or_default();
        let p = p.rsplit_once('.').map_or(p, |(name, _)| name);
        url::form_urlencoded::parse(format!("p={}", p.replace('+', "%2B")).as_bytes())
            .next()
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    };
    clean(&found.unwrap_or_else(last), 100)
}

fn decode(r: &Resp) -> String {
    let head = String::from_utf8_lossy(&r.body[..r.body.len().min(4096)]);
    let label = r
        .headers
        .get("content-type")
        .and_then(|h| charset(h))
        .or_else(|| charset(&head));
    let enc = label
        .and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    enc.decode(&r.body).0.into_owned()
}

fn charset(s: &str) -> Option<String> {
    let low = s.to_ascii_lowercase();
    let v = low
        .split_once("charset=")?
        .1
        .trim_start_matches(['"', '\'', ' ']);
    let end = v.find(['"', '\'', ' ', ';', '>', '/']).unwrap_or(v.len());
    Some(v[..end].to_string()).filter(|v| !v.is_empty())
}

fn entity(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        let code = match n.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => n.parse().ok()?,
        };
        return char::from_u32(code);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "hellip" => '…',
        "middot" => '·',
        "bull" => '•',
        "times" => '×',
        "reg" => '®',
        "trade" => '™',
        "copy" => '©',
        "deg" => '°',
        "yen" => '¥',
        "pound" => '£',
        "euro" => '€',
        _ => return None,
    })
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let end = rest.bytes().take(10).position(|b| b == b';');
        match end.and_then(|e| entity(&rest[..e]).map(|c| (c, e))) {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

/// The words of a piece of HTML, without scripts and styles.
fn words(html: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for t in Tags::new(html) {
        out.push_str(html.get(at..t.start).unwrap_or_default());
        out.push(' ');
        at = t.end + t.raw.len();
    }
    // What follows an unfinished tag is part of the tag.
    let tail = &html[at.min(html.len())..];
    let cut = tail
        .char_indices()
        .find(|(i, c)| *c == '<' && opens(&tail[*i..]));
    out.push_str(&tail[..cut.map_or(tail.len(), |(i, _)| i)]);
    out
}

/// Text someone else wrote, made safe to show: no tags, control characters or direction marks.
/// Two rounds, because shops escape names twice.
pub fn clean(s: &str, max: usize) -> String {
    let mut s = s.to_string();
    for _ in 0..2 {
        if s.contains(['<', '&']) {
            s = unescape(&words(&s));
        }
    }
    if s.contains('<') {
        s = words(&s);
    }
    let shown: String = s
        .chars()
        .filter(|c| !matches!(*c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{fffd}'))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    clip(&shown.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

/// Whole addresses of images, without repeats, in the order given.
pub fn images(base: &Url, found: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for s in found {
        let s = unescape(s.trim());
        if s.is_empty() || out.len() >= MAX_IMAGES {
            continue;
        }
        if let Ok(u) = base.join(&s)
            && matches!(u.scheme(), "http" | "https")
            && u.username().is_empty()
            && u.password().is_none()
            && !out.iter().any(|o| o == u.as_str())
        {
            out.push(u.into());
        }
    }
    out
}

/// The `src` of every image in a piece of HTML.
pub fn sources(html: &str) -> Vec<String> {
    Tags::new(html)
        .filter(|t| t.is("img"))
        .filter_map(|t| t.attr("src"))
        .collect()
}

struct Tag<'a> {
    name: &'a str,
    attrs: &'a str,
    close: bool,
    start: usize,
    /// Just after `>`.
    end: usize,
    /// The body of a script or a style, which is not HTML.
    raw: &'a str,
}

impl Tag<'_> {
    fn is(&self, name: &str) -> bool {
        !self.close && self.name.eq_ignore_ascii_case(name)
    }

    fn attr(&self, name: &str) -> Option<String> {
        let b = self.attrs.as_bytes();
        let mut i = 0;
        let skip = |mut i: usize, f: fn(u8) -> bool| {
            while i < b.len() && f(b[i]) {
                i += 1;
            }
            i
        };
        while i < b.len() {
            i = skip(i, |c| c.is_ascii_whitespace() || c == b'/');
            let from = i;
            i = skip((i + 1).min(b.len()), |c| {
                !c.is_ascii_whitespace() && c != b'=' && c != b'/'
            });
            let hit = self
                .attrs
                .get(from..i)
                .is_some_and(|n| n.eq_ignore_ascii_case(name));
            let eq = skip(i, |c| c.is_ascii_whitespace());
            let mut value = "";
            if b.get(eq) == Some(&b'=') {
                let v = skip(eq + 1, |c| c.is_ascii_whitespace());
                if let Some(q @ (b'"' | b'\'')) = b.get(v).copied() {
                    let end = b[v + 1..]
                        .iter()
                        .position(|c| *c == q)
                        .map_or(b.len(), |n| v + 1 + n);
                    value = &self.attrs[v + 1..end];
                    i = (end + 1).min(b.len());
                } else {
                    i = skip(v, |c| !c.is_ascii_whitespace());
                    value = &self.attrs[v..i];
                }
            }
            if hit {
                return Some(unescape(value));
            }
        }
        None
    }
}

/// Whether `<` starts a tag here and not a smaller-than sign.
fn opens(s: &str) -> bool {
    s.as_bytes()
        .get(1)
        .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'/' | b'!' | b'?'))
}

struct Tags<'a> {
    s: &'a str,
    at: usize,
    /// No comment ends after this point, so `<!--` is not looked for again.
    open_comment: bool,
}

impl<'a> Tags<'a> {
    fn new(s: &'a str) -> Self {
        Tags {
            s,
            at: 0,
            open_comment: false,
        }
    }
}

/// The index of the `>` that ends the tag starting at `from`. Quotes count only after `=`.
fn tag_end(s: &str, from: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = from;
    let mut value = false;
    while i < b.len() {
        match b[i] {
            b'>' => return Some(i),
            b'=' => value = true,
            q @ (b'"' | b'\'') if value => {
                let Some(n) = s[i + 1..].find(q as char) else {
                    return s[from..].find('>').map(|n| from + n);
                };
                i += n + 1;
                value = false;
            }
            c if c.is_ascii_whitespace() => {}
            _ => value = false,
        }
        i += 1;
    }
    None
}

impl<'a> Iterator for Tags<'a> {
    type Item = Tag<'a>;

    fn next(&mut self) -> Option<Tag<'a>> {
        loop {
            let start = self.at + self.s.get(self.at..)?.find('<')?;
            let rest = &self.s[start..];
            if !opens(rest) {
                self.at = start + 1;
                continue;
            }
            if rest.starts_with("<!--") && !self.open_comment {
                match rest.find("-->") {
                    Some(n) => {
                        let end = start + n + 3;
                        self.at = end;
                        return Some(Tag {
                            name: "!",
                            attrs: "",
                            close: true,
                            start,
                            end,
                            raw: "",
                        });
                    }
                    None => self.open_comment = true,
                }
            }
            let close = rest.as_bytes()[1] == b'/';
            let from = start + 1 + usize::from(close);
            let gt = tag_end(self.s, from)?;
            let inside = &self.s[from..gt];
            let cut = inside
                .find(|c: char| c.is_ascii_whitespace() || c == '/')
                .unwrap_or(inside.len());
            let (name, attrs) = inside.split_at(cut);
            let end = gt + 1;
            let mut raw = "";
            if !close && (name.eq_ignore_ascii_case("script") || name.eq_ignore_ascii_case("style"))
            {
                raw = &self.s[end..closing(self.s, end, name)];
            }
            self.at = end + raw.len();
            return Some(Tag {
                name,
                attrs,
                close,
                start,
                end,
                raw,
            });
        }
    }
}

/// Where `</name` starts at or after `from`, or the end.
fn closing(s: &str, from: usize, name: &str) -> usize {
    let mut at = from;
    while let Some(n) = s[at..].find("</") {
        let i = at + n;
        if s.as_bytes()[i + 2..]
            .get(..name.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(name.as_bytes()))
        {
            return i;
        }
        at = i + 2;
    }
    s.len()
}

/// The inside of the element that starts before `from`. Bounded, so that a page full of unclosed elements stays fast.
fn inside<'a>(html: &'a str, from: usize, name: &str) -> &'a str {
    const MOST: usize = 20_000;
    let rest = &html[from..];
    let mut end = rest.len().min(MOST);
    while !rest.is_char_boundary(end) {
        end -= 1;
    }
    &rest[..closing(&rest[..end], 0, name)]
}

/// The words of the first element with this id.
fn by_id(html: &str, id: &str) -> Option<String> {
    let mark = [format!(" id=\"{id}\""), format!(" id='{id}'")];
    let at = mark.iter().find_map(|m| html.find(m))?;
    let from = html[..at].rfind('<')?;
    let t = Tags::new(&html[from..]).next()?;
    Some(clean(inside(html, from + t.end, t.name), MAX_NAME)).filter(|s| !s.is_empty())
}

struct Doc<'a> {
    url: &'a Url,
    html: &'a str,
    title: String,
    /// Lowercase name or property.
    meta: Vec<(String, String)>,
    data: Vec<Value>,
}

impl<'a> Doc<'a> {
    fn new(url: &'a Url, html: &'a str) -> Self {
        let (mut title, mut meta, mut data) = (String::new(), vec![], vec![]);
        for t in Tags::new(html) {
            if t.is("title") && title.is_empty() {
                title = clean(inside(html, t.end, "title"), MAX_NAME);
            } else if t.is("meta") {
                if let Some(k) = t.attr("property").or_else(|| t.attr("name"))
                    && let Some(v) = t.attr("content").filter(|v| !v.trim().is_empty())
                {
                    meta.push((k.to_lowercase(), v));
                }
            } else if t.is("script")
                && !t.raw.is_empty()
                && t.attr("type")
                    .is_some_and(|k| k.to_lowercase().contains("ld+json"))
            {
                data.extend(linked(t.raw));
            }
        }
        Doc {
            url,
            html,
            title,
            meta,
            data,
        }
    }

    fn meta(&self, names: &[&str]) -> Option<&str> {
        names.iter().find_map(|n| {
            self.meta
                .iter()
                .find(|(k, _)| k == n)
                .map(|(_, v)| v.as_str())
        })
    }

    fn metas(&self, name: &str) -> Vec<String> {
        self.meta
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .collect()
    }

    /// The literal assigned right after `mark`.
    fn literal(&self, mark: &str) -> Option<Value> {
        let rest = &self.html[self.html.find(mark)? + mark.len()..];
        literal(&rest[rest.find(['{', '['])?..])
    }
}

fn linked(raw: &str) -> Option<Value> {
    serde_json::from_str(raw.trim()).ok().or_else(|| {
        let s = if raw.contains("&quot;") {
            unescape(raw)
        } else {
            raw.to_string()
        };
        literal(&s[s.find(['{', '['])?..])
    })
}

/// A JavaScript object or array as JSON. Allows what pages get wrong or JSON does not have: bare keys, single quotes,
/// commas before a closing bracket, line breaks in strings, comments. Anything that has to run is `None`.
fn literal(s: &str) -> Option<Value> {
    let mut out = String::with_capacity(s.len().min(1 << 20));
    let mut depth = 0usize;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        match c {
            '"' | '\'' => {
                out.push('"');
                loop {
                    match it.next()?.1 {
                        q if q == c => break,
                        '\\' => match it.next()?.1 {
                            'x' => {
                                out.push_str("\\u00");
                                out.push(it.next()?.1);
                                out.push(it.next()?.1);
                            }
                            e @ ('u' | '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') => {
                                out.push('\\');
                                out.push(e);
                            }
                            '\n' => {}
                            e => out.push(e),
                        },
                        '"' => out.push_str("\\\""),
                        e if e < ' ' => out.push(' '),
                        e => out.push(e),
                    }
                }
                out.push('"');
            }
            '{' | '[' => {
                depth += 1;
                out.push(c);
            }
            '}' | ']' => {
                if out.ends_with(',') {
                    out.pop();
                }
                out.push(c);
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return serde_json::from_str(&out).ok();
                }
            }
            ',' | ':' => out.push(c),
            '/' if s[i..].starts_with("//") => while it.next_if(|(_, c)| *c != '\n').is_some() {},
            '/' if s[i..].starts_with("/*") => {
                let end = i + s[i..].find("*/")? + 2;
                while it.next_if(|(n, _)| *n < end).is_some() {}
            }
            c if c.is_whitespace() => {}
            c if c.is_alphanumeric() || matches!(c, '_' | '$' | '-' | '+' | '.') => {
                let mut end = i + c.len_utf8();
                while let Some((n, w)) = it.next_if(|(_, w)| {
                    w.is_alphanumeric() || matches!(w, '_' | '$' | '-' | '+' | '.')
                }) {
                    end = n + w.len_utf8();
                }
                let word = &s[i..end];
                while it.next_if(|(_, c)| c.is_whitespace()).is_some() {}
                match it.peek() {
                    Some((_, ':')) => out.push_str(&format!("\"{word}\"")),
                    Some((_, '(')) => return None,
                    _ if matches!(word, "true" | "false" | "null") => out.push_str(word),
                    _ => match word.parse::<f64>().ok().filter(|n| n.is_finite()) {
                        Some(_) if serde_json::from_str::<Value>(word).is_ok() => {
                            out.push_str(word)
                        }
                        Some(n) => out.push_str(&n.to_string()),
                        None => out.push_str("null"),
                    },
                }
            }
            _ => return None,
        }
    }
    None
}

/// The first value under this key, nearest first.
fn dig<'a>(v: &'a Value, key: &str) -> &'a Value {
    let mut level = vec![v];
    while !level.is_empty() {
        let mut next = vec![];
        for v in level {
            match v {
                Value::Object(m) => {
                    if let Some(x) = m.get(key).filter(|x| !x.is_null()) {
                        return x;
                    }
                    next.extend(m.values());
                }
                Value::Array(a) => next.extend(a),
                _ => {}
            }
        }
        level = next;
    }
    &Value::Null
}

/// A value that may come alone or in a list.
fn each(v: &Value) -> Vec<&Value> {
    match v {
        Value::Null => vec![],
        Value::Array(a) => a.iter().filter(|x| !x.is_null()).collect(),
        v => vec![v],
    }
}

fn say(v: &Value) -> String {
    match v {
        Value::String(s) => clean(s, MAX_NAME),
        Value::Number(n) => n.to_string(),
        Value::Object(m) => m.get("name").map(say).unwrap_or_default(),
        _ => String::new(),
    }
}

/// A price above zero. Pages write 0 where they have none.
/// `number` takes the comma of `1,299.50` and the dot of `Rs. 1,299` for decimal points, and a range for nothing.
fn amount(s: &str) -> Option<f64> {
    let from = s.find(|c: char| c.is_ascii_digit())?;
    let fraction = s[..from]
        .strip_suffix('.')
        .is_some_and(|b| !b.ends_with(|c: char| c.is_alphabetic() || c == '/'));
    let s = s[from - usize::from(fraction)..]
        .split(['-', '~', '–', '—'])
        .next()?;
    match (s.find(','), s.rfind('.')) {
        (Some(comma), Some(dot)) if comma < dot => number(&s.replace(',', "")),
        _ => number(s),
    }
    .filter(|n| n.is_finite())
}

fn cost(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| amount(v.as_str()?))
        .filter(|n| n.is_finite() && *n > 0.0)
}

fn count(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_f64().map(|n| n as i64))
        .or_else(|| number(v.as_str()?).map(|n| n as i64))
        .map(|n| n.max(0))
}

fn image_of(v: &Value) -> Option<String> {
    ["contentUrl", "url", "@id"]
        .iter()
        .find_map(|k| v[*k].as_str())
        .or(v.as_str())
        .map(String::from)
}

/// `https://schema.org/OutOfStock`, `out of stock` and `oos`: whether it cannot be bought now, and whether for good.
fn availability(s: &str) -> (bool, bool) {
    let last = s.rsplit(['/', '#']).next().unwrap_or_default();
    let word: String = last
        .chars()
        .filter(char::is_ascii_alphabetic)
        .collect::<String>()
        .to_lowercase();
    let ended = word == "discontinued";
    (
        ended
            || matches!(
                word.as_str(),
                "outofstock" | "soldout" | "oos" | "instoreonly"
            ),
        ended,
    )
}

/// One buyable form of a product, before the cheapest of them becomes the price.
#[derive(Default)]
struct Form {
    /// Keys the page gives, most stable first; empty where it gives none.
    keys: Vec<String>,
    name: String,
    price: Option<f64>,
    stock: Option<i64>,
}

/// The price is the lowest of all forms, sold out or not, so that it does not move with the stock.
fn put_forms(f: &mut Found, forms: Vec<Form>) {
    let differ = |of: &dyn Fn(&Form) -> &str| {
        let mut seen = std::collections::HashSet::new();
        forms
            .iter()
            .all(|v| !of(v).is_empty() && seen.insert(of(v).to_string()))
    };
    let price = forms.iter().filter_map(|v| v.price).min_by(f64::total_cmp);
    f.price = price.unwrap_or(f.price);
    let named = forms.len() > 1 && differ(&|v| &v.name);
    if !named {
        if let [one] = forms.as_slice() {
            f.stock = one.stock.or(f.stock);
        }
        f.sold_out |= !forms.is_empty() && forms.iter().all(|v| v.stock == Some(0));
        return;
    }
    let width = forms.iter().map(|v| v.keys.len()).min().unwrap_or(0);
    let column = (0..width).find(|i| differ(&|v| &v.keys[*i]));
    f.options = forms
        .into_iter()
        .map(|v| FoundOption {
            key: column.map_or_else(|| v.name.clone(), |i| v.keys[i].clone()),
            extra: v
                .price
                .map_or(0.0, |p| ((p - f.price) * 1000.0).round() / 1000.0),
            name: v.name,
            stock: v.stock,
        })
        .collect();
}

/// Takes from `more` what `f` does not have.
fn fill(f: &mut Found, more: Found) {
    let text = |a: &mut String, b: String| {
        if a.is_empty() {
            *a = b;
        }
    };
    text(&mut f.no, more.no);
    text(&mut f.name, more.name);
    text(&mut f.seller, more.seller);
    // A price only means something with its own currency.
    if f.price <= 0.0 && f.options.is_empty() {
        f.price = more.price;
        if !more.currency.is_empty() {
            f.currency = more.currency;
        }
        f.options = more.options;
    } else {
        text(&mut f.currency, more.currency);
    }
    f.local_fee = f.local_fee.or(more.local_fee);
    f.stock = f.stock.or(more.stock);
    f.moq = f.moq.max(more.moq);
    if f.images.is_empty() {
        f.images = more.images;
    }
}

fn generic(doc: &Doc) -> Option<Found> {
    let mut found = linked_product(doc);
    for more in [marked_product(doc), shared_product(doc, found.is_some())]
        .into_iter()
        .flatten()
    {
        match &mut found {
            Some(f) => fill(f, more),
            None => found = Some(more),
        }
    }
    // Some shops put a long made-up key in the data; the number in the address is the one people know.
    let known = |n: &str| !n.is_empty() && doc.url.as_str().contains(n);
    if let Some(f) = &mut found
        && !known(&f.no)
        && let Some(n) = doc.meta(&["product:retailer_item_id"]).filter(|n| known(n))
    {
        f.no = clean(n, 100);
    }
    found
}

fn is_type(v: &Value, names: &[&str]) -> bool {
    each(&v["@type"])
        .iter()
        .filter_map(|t| t.as_str())
        .any(|t| {
            let t = t.rsplit(['/', ':']).next().unwrap_or_default();
            names.iter().any(|n| n.eq_ignore_ascii_case(t))
        })
}

fn products<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| products(x, out)),
        Value::Object(_)
            if is_type(
                v,
                &[
                    "Product",
                    "ProductGroup",
                    "IndividualProduct",
                    "ProductModel",
                ],
            ) =>
        {
            let group = &v["isVariantOf"];
            out.push(if each(&group["hasVariant"]).is_empty() {
                v
            } else {
                group
            });
        }
        Value::Object(_) => ["@graph", "mainEntity", "mainEntityOfPage"]
            .iter()
            .for_each(|k| products(&v[*k], out)),
        _ => {}
    }
}

/// JSON-LD: https://schema.org/Product
fn linked_product(doc: &Doc) -> Option<Found> {
    let mut all = vec![];
    doc.data.iter().for_each(|v| products(v, &mut all));
    let here = doc.url.path().trim_end_matches('/');
    let score = |v: &Value| {
        let named = |k: &str| {
            v[k].as_str()
                .is_some_and(|s| here.len() > 1 && s.contains(here))
        };
        (
            named("url") || named("@id"),
            !each(&v["hasVariant"]).is_empty(),
            !v["offers"].is_null(),
        )
    };
    let v = all.iter().rev().max_by_key(|v| score(v))?;
    let mut f = Found {
        name: say(&v["name"]),
        no: ["productGroupID", "productID", "sku", "mpn"]
            .iter()
            .map(|k| say(&v[*k]))
            .find(|s| !s.is_empty())
            .unwrap_or_default(),
        images: images(doc.url, each(&v["image"]).into_iter().filter_map(image_of)),
        ..Found::default()
    };
    let whole = |o: &'_ Value| -> Value {
        // `{"@id": "#offer"}` points at another part of the same data.
        match (o.as_object().map(|m| m.len()), o["@id"].as_str()) {
            (Some(1), Some(id)) => doc
                .data
                .iter()
                .find_map(|d| pointed(d, id))
                .cloned()
                .unwrap_or(Value::Null),
            _ => o.clone(),
        }
    };
    let variants: Vec<Value> = each(&v["hasVariant"]).into_iter().map(whole).collect();
    let mut offers: Vec<(Option<&Value>, Value)> = vec![];
    for p in &variants {
        let o = each(&p["offers"])
            .first()
            .map(|o| whole(o))
            .unwrap_or(Value::Null);
        offers.push((Some(p), o));
    }
    if variants.is_empty() {
        for o in each(&v["offers"]).into_iter().map(whole) {
            match each(&o["offers"]).as_slice() {
                [] => offers.push((None, o)),
                inner => offers.extend(inner.iter().map(|i| (None, whole(i)))),
            }
        }
    }
    if f.images.is_empty() {
        f.images = images(
            doc.url,
            variants
                .iter()
                .flat_map(|p| each(&p["image"]))
                .filter_map(image_of),
        );
    }
    let axes = each(&v["variesBy"]);
    let mut forms = vec![];
    for (p, o) in &offers {
        let (price, currency) = offer_price(o);
        if f.currency.is_empty() {
            f.currency = currency;
        }
        if f.seller.is_empty() {
            f.seller = say(&o["seller"]);
        }
        if let [d] = each(&o["shippingDetails"]).as_slice()
            && f.local_fee.is_none()
        {
            let rate = &d["shippingRate"];
            f.local_fee = rate["value"]
                .as_f64()
                .or_else(|| amount(rate["value"].as_str()?))
                .filter(|_| say(&rate["currency"]) == f.currency);
        }
        let (out, ended) = availability(o["availability"].as_str().unwrap_or_default());
        f.ended |= ended;
        let of = p.unwrap_or(o);
        // Shopify's number of the option, the same one its own data uses.
        let link = [&o["url"], &of["url"]].iter().find_map(|u| {
            u.as_str()?
                .split_once("variant=")
                .map(|(_, id)| id.chars().take_while(char::is_ascii_digit).collect())
        });
        let mut keys: Vec<String> = vec![link.unwrap_or_default()];
        keys.extend(
            [
                "sku",
                "gtin",
                "gtin13",
                "gtin12",
                "gtin14",
                "gtin8",
                "mpn",
                "productID",
                "@id",
            ]
            .map(|k| say(&of[k])),
        );
        forms.push(Form {
            keys,
            name: form_name(of, &axes, &f.name),
            price,
            stock: if out {
                Some(0)
            } else {
                count(&o["inventoryLevel"]["value"])
            },
        });
    }
    put_forms(&mut f, forms);
    Some(f)
}

fn pointed<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    match v {
        Value::Array(a) => a.iter().find_map(|x| pointed(x, id)),
        Value::Object(m) if m.len() > 1 && v["@id"].as_str() == Some(id) => Some(v),
        Value::Object(_) => pointed(&v["@graph"], id),
        _ => None,
    }
}

fn offer_price(o: &Value) -> (Option<f64>, String) {
    let mut from = vec![o];
    // The crossed-out price is not what a buyer pays.
    from.extend(each(&o["priceSpecification"]).into_iter().filter(|s| {
        let kind = s["priceType"].as_str().unwrap_or_default();
        !["ListPrice", "StrikethroughPrice", "SRP", "MSRP"]
            .iter()
            .any(|k| kind.ends_with(k))
    }));
    let price = from.iter().find_map(|v| {
        ["price", "lowPrice", "minPrice"]
            .iter()
            .find_map(|k| cost(&v[*k]))
    });
    let currency = from
        .iter()
        .map(|v| say(&v["priceCurrency"]))
        .find(|c| !c.is_empty())
        .unwrap_or_default();
    (price, iso(&currency))
}

fn iso(s: &str) -> String {
    let s = s.trim().to_uppercase();
    if s.len() == 3 && s.bytes().all(|b| b.is_ascii_uppercase()) {
        s
    } else {
        String::new()
    }
}

/// What makes this form different: `Red / L`.
fn form_name(v: &Value, axes: &[&Value], product: &str) -> String {
    let extra = each(&v["additionalProperty"]);
    let axis = |a: &str| {
        let a = a.rsplit('/').next().unwrap_or_default();
        let own = say(&v[a]);
        if !own.is_empty() {
            return own;
        }
        extra
            .iter()
            .find(|p| say(&p["name"]).eq_ignore_ascii_case(a))
            .map(|p| say(&p["value"]))
            .unwrap_or_default()
    };
    let parts: Vec<String> = axes
        .iter()
        .filter_map(|a| a.as_str())
        .map(axis)
        .filter(|s| !s.is_empty())
        .collect();
    if !parts.is_empty() {
        return parts.join(" / ");
    }
    let name = [&v["name"], &v["itemOffered"], &v["sku"]]
        .into_iter()
        .map(say)
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let rest = name
        .strip_prefix(product)
        .unwrap_or(&name)
        .trim_matches([' ', '-', '–', '/', ',', ':', '(', ')']);
    if rest.is_empty() {
        name
    } else {
        rest.to_string()
    }
}

/// Microdata: `itemscope`, `itemtype`, `itemprop`. Only the first product: the others are recommendations.
fn marked_product(doc: &Doc) -> Option<Found> {
    if !doc.html.contains("itemprop") {
        return None;
    }
    const VOID: [&str; 8] = ["meta", "link", "img", "br", "input", "hr", "source", "wbr"];
    // Scopes only: tag name, open elements of that name since, type. Other elements are often left unclosed.
    let mut scopes: Vec<(&str, usize, String)> = vec![];
    let mut got: Vec<(String, String)> = vec![];
    for t in Tags::new(doc.html) {
        let same = scopes
            .iter_mut()
            .filter(|(n, ..)| n.eq_ignore_ascii_case(t.name));
        if t.close {
            same.for_each(|s| s.1 -= 1);
            if let Some(i) = scopes.iter().position(|s| s.1 == 0) {
                let ended = scopes.drain(i..).any(|(.., k)| k == "product");
                if ended && got.iter().any(|(k, _)| k == "name") {
                    break;
                }
            }
            continue;
        }
        let void = VOID.iter().any(|v| v.eq_ignore_ascii_case(t.name)) || t.attrs.ends_with('/');
        if !void {
            same.for_each(|s| s.1 += 1);
        }
        if !t.attrs.contains("item") {
            continue;
        }
        if got.len() < 200
            && let Some(prop) = t.attr("itemprop")
            && scopes.iter().any(|(.., k)| k == "product")
            && scopes
                .last()
                .is_some_and(|(.., k)| matches!(k.as_str(), "product" | "offer" | "aggregateoffer"))
        {
            let prop = prop.trim().to_lowercase();
            let link = matches!(prop.as_str(), "image" | "availability");
            let value = t
                .attr("content")
                .or_else(|| {
                    ["src", "href"]
                        .iter()
                        .filter(|_| link)
                        .find_map(|a| t.attr(a))
                })
                .unwrap_or_else(|| inside(doc.html, t.end, t.name).to_string());
            got.push((prop, value));
        }
        if !void
            && scopes.len() < 64
            && t.attr("itemscope").is_some()
            && let Some(kind) = t.attr("itemtype")
        {
            scopes.push((
                t.name,
                1,
                kind.rsplit('/').next().unwrap_or_default().to_lowercase(),
            ));
        }
    }
    let one = |names: &[&str]| {
        names
            .iter()
            .find_map(|n| got.iter().find(|(k, _)| k == n))
            .map(|(_, v)| v.as_str())
    };
    let (sold_out, ended) = availability(one(&["availability"]).unwrap_or_default());
    let f = Found {
        name: clean(one(&["name"])?, MAX_NAME),
        no: clean(one(&["productid", "sku"]).unwrap_or_default(), 100),
        price: one(&["price", "lowprice"])
            .and_then(|p| amount(&clean(p, 100)))
            .filter(|p| *p > 0.0)
            .unwrap_or(0.0),
        currency: iso(one(&["pricecurrency"]).unwrap_or_default()),
        images: images(
            doc.url,
            got.iter()
                .filter(|(k, _)| k == "image")
                .map(|(_, v)| v.clone()),
        ),
        sold_out,
        ended,
        ..Found::default()
    };
    Some(f).filter(|f| !f.name.is_empty())
}

/// The tags pages carry for being shared: `og:` and `product:`.
fn shared_product(doc: &Doc, known: bool) -> Option<Found> {
    let price = [
        "product:sale_price:amount",
        "product:price:amount",
        "og:price:amount",
    ]
    .iter()
    .find_map(|k| amount(doc.meta(&[k])?).filter(|p| *p > 0.0));
    let kind = doc.meta(&["og:type"]).unwrap_or_default().to_lowercase();
    if !known
        && price.is_none()
        && !matches!(kind.as_str(), "product" | "og:product" | "product.item")
    {
        return None;
    }
    let seller = clean(doc.meta(&["og:site_name"]).unwrap_or_default(), 100);
    let title = clean(
        doc.meta(&["og:title", "twitter:title"]).unwrap_or_default(),
        MAX_NAME,
    );
    let name = title
        .strip_suffix(seller.as_str())
        .map(|s| s.trim_end())
        .filter(|_| !seller.is_empty())
        .and_then(|s| s.strip_suffix(['|', '-', '–', '—', ':']))
        .map_or(title.clone(), |s| s.trim_end().to_string());
    let (sold_out, ended) = availability(
        doc.meta(&["product:availability", "og:availability"])
            .unwrap_or_default(),
    );
    Some(Found {
        no: clean(
            doc.meta(&["product:retailer_item_id"]).unwrap_or_default(),
            100,
        ),
        name,
        seller,
        price: price.unwrap_or(0.0),
        currency: iso(doc
            .meta(&["product:price:currency", "og:price:currency"])
            .unwrap_or_default()),
        images: images(
            doc.url,
            [doc.metas("og:image:secure_url"), doc.metas("og:image")]
                .into_iter()
                .find(|v| !v.is_empty())
                .unwrap_or_default(),
        ),
        sold_out,
        ended,
        ..Found::default()
    })
}

/// 1688 keeps the whole page as `window.context`.
fn alibaba(doc: &Doc) -> Option<Found> {
    let all = ["window.contextPath,", "__INIT_DATA"]
        .iter()
        .find_map(|m| doc.literal(m))
        .filter(|v| dig(v, "orderParam").is_object() || dig(v, "skuModel").is_object())?;
    let order = dig(&all, "orderParam");
    let moq = count(&order["beginNum"]).unwrap_or(1);
    // Prices by quantity: what one piece costs at the smallest order.
    let by_quantity = each(&order["skuParam"]["skuRangePrices"])
        .into_iter()
        .filter_map(|r| Some((count(&r["beginAmount"]).unwrap_or(0), cost(&r["price"])?)))
        .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
        .map(|(_, p)| p);
    let props: Vec<Vec<String>> = each(&dig(&all, "skuModel")["skuProps"])
        .iter()
        .map(|p| each(&p["value"]).iter().map(|v| say(&v["name"])).collect())
        .collect();
    let mut forms: Vec<(Vec<usize>, Form)> = vec![];
    if let Some(skus) = dig(&all, "skuInfoMap").as_object() {
        for (k, s) in skus {
            let parts: Vec<String> = unescape(s["specAttrs"].as_str().unwrap_or(k))
                .split('>')
                .map(|p| clean(p, 100))
                .collect();
            let rank = parts
                .iter()
                .zip(&props)
                .map(|(p, values)| values.iter().position(|v| v == p).unwrap_or(usize::MAX))
                .collect();
            let form = Form {
                keys: vec![say(&s["skuId"]), say(&s["specId"])],
                name: parts.join(" / "),
                price: cost(&s["discountPrice"])
                    .or_else(|| cost(&s["price"]))
                    .or(by_quantity),
                stock: count(&s["canBookCount"]),
            };
            forms.push((rank, form));
        }
    }
    forms.sort_by(|a, b| a.0.cmp(&b.0));
    let name = [dig(&all, "offerTitle"), dig(&all, "subject")]
        .into_iter()
        .map(say)
        .find(|s| !s.is_empty());
    let pictures = [dig(&all, "mainImage"), dig(&all, "offerImgList")]
        .into_iter()
        .find(|v| v.is_array())
        .unwrap_or(&Value::Null);
    let stock = count(&order["canBookedAmount"]);
    let mut f = Found {
        name: name.unwrap_or_else(|| {
            doc.title
                .trim_end_matches("阿里巴巴")
                .trim_end_matches([' ', '-'])
                .to_string()
        }),
        seller: [dig(&all, "companyName"), dig(&all, "sellerLoginId")]
            .into_iter()
            .map(say)
            .find(|s| !s.is_empty())
            .unwrap_or_default(),
        price: by_quantity.unwrap_or(0.0),
        currency: "CNY".into(),
        local_fee: if dig(&all, "freeDeliverFee") == &Value::Bool(true) {
            Some(0.0)
        } else {
            cost(&dig(&all, "freightInfo")["totalCost"])
        },
        stock,
        moq,
        images: images(doc.url, each(pictures).into_iter().filter_map(image_of)),
        sold_out: stock == Some(0),
        ..Found::default()
    };
    put_forms(&mut f, forms.into_iter().map(|(_, v)| v).collect());
    Some(f)
}

/// AliExpress sends the name and the images; a signed call of the page's own script brings the price and the options.
fn aliexpress(doc: &Doc) -> Result<Option<Found>, Fail> {
    let Some(mut f) = generic(doc) else {
        return Ok(None);
    };
    if f.name.is_empty() && doc.html.contains("ItemDetailResp") {
        return Err(Fail::Gone);
    }
    if let Some((name, _)) = f.name.rsplit_once(" - AliExpress") {
        f.name = name.to_string();
    }
    f.seller = String::new();
    let pictures = doc.literal("\"imagePathList\":").unwrap_or(Value::Null);
    let pictures = images(doc.url, each(&pictures).into_iter().filter_map(image_of));
    if !pictures.is_empty() {
        f.images = pictures;
    }
    Ok(Some(f))
}

/// Each form of an Amazon product has its own number and page, so the page is read as one product without options.
fn amazon(doc: &Doc) -> Option<Found> {
    let name = by_id(doc.html, "productTitle")?;
    let host = doc.url.host_str().unwrap_or_default();
    let ways = doc
        .literal("twister-plus-buying-options-price-data\"")
        .unwrap_or(Value::Null);
    let ways: Vec<&Value> = ways
        .as_object()
        .map(|m| m.values().flat_map(each).collect())
        .unwrap_or_default();
    let way = ways
        .iter()
        .find(|w| w["buyingOptionType"] == "NEW")
        .or_else(|| ways.iter().find(|w| w["buyingOptionType"] != "USED"));
    let mut price = way.and_then(|w| cost(&w["priceAmount"]));
    let mut currency = way
        .map(|w| money(w["currencySymbol"].as_str().unwrap_or_default(), host))
        .unwrap_or_default();
    for id in [
        "corePriceDisplay_desktop_feature_div",
        "corePrice_feature_div",
    ] {
        let shown = doc
            .html
            .find(&format!(" id=\"{id}\""))
            .and_then(|at| doc.html[at..].split("class=\"a-offscreen\">").nth(1))
            .and_then(|s| s.split('<').next())
            .map(unescape);
        if price.is_none()
            && let Some(s) = shown
        {
            price = amount(&s).filter(|p| *p > 0.0);
            currency = money(&s, host);
        }
    }
    let state = by_id(doc.html, "availability")
        .unwrap_or_default()
        .to_lowercase();
    const NONE_LEFT: [&str; 9] = [
        "unavailable",
        "out of stock",
        "nicht verfügbar",
        "indisponible",
        "no disponible",
        "non disponibile",
        "在庫切れ",
        "お取り扱いできません",
        "이용할 수 없",
    ];
    let pictures = doc
        .html
        .find("'colorImages'")
        .and_then(|at| {
            let s = &doc.html[at..];
            literal(&s[s.find('[')?..])
        })
        .unwrap_or(Value::Null);
    let mut pictures: Vec<String> = each(&pictures)
        .into_iter()
        .filter_map(|p| {
            p["hiRes"]
                .as_str()
                .or(p["large"].as_str())
                .map(String::from)
        })
        .collect();
    if pictures.is_empty() {
        let main = Tags::new(doc.html)
            .find(|t| t.is("img") && t.attr("id").is_some_and(|i| i == "landingImage"));
        pictures.extend(main.and_then(|t| {
            t.attr("data-old-hires")
                .filter(|s| !s.is_empty())
                .or_else(|| t.attr("src"))
        }));
    }
    // Amazon converts to the visitor's currency and keeps fractions that currency does not have.
    if matches!(currency.as_str(), "KRW" | "JPY") {
        price = price.map(f64::round);
    }
    Some(Found {
        name,
        seller: by_id(doc.html, "sellerProfileTriggerId").unwrap_or_default(),
        price: price.unwrap_or(0.0),
        currency: if price.is_some() {
            currency
        } else {
            String::new()
        },
        images: images(doc.url, pictures),
        sold_out: price.is_none() && NONE_LEFT.iter().any(|w| state.contains(w)),
        ..Found::default()
    })
}

/// The currency in front of a price: `KRW 14,898`, or a sign whose meaning depends on the shop's country.
fn money(shown: &str, host: &str) -> String {
    let word: String = shown
        .trim()
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect();
    if word.len() == 3 {
        return iso(&word);
    }
    let country = host.rsplit('.').next().unwrap_or_default();
    match shown {
        s if s.contains('€') => "EUR",
        s if s.contains('£') => "GBP",
        s if s.contains('₹') => "INR",
        s if s.contains(['¥', '\u{ffe5}', '円']) => "JPY",
        s if s.contains('$') => match country {
            "com" => "USD",
            "ca" => "CAD",
            "au" => "AUD",
            "mx" => "MXN",
            "sg" => "SGD",
            _ => "",
        },
        _ => "",
    }
    .into()
}

/// `/products/<handle>.js`: https://shopify.dev/docs/api/ajax/reference/product
fn shopify_address(url: &Url) -> Option<Url> {
    let (before, handle) = url.path().split_once("/products/")?;
    let handle = handle.split('/').next().filter(|h| !h.is_empty())?;
    let locale = before
        .split_once("/collections/")
        .map_or(before, |(l, _)| l);
    let handle = handle.trim_end_matches(".json").trim_end_matches(".js");
    url.join(&format!("{locale}/products/{handle}.js")).ok()
}

fn shopify(
    http: &dyn Http,
    at: &Url,
    doc: &Doc,
    page: Option<Found>,
) -> Result<Option<Found>, Fail> {
    let r = http.send(ask(at, "application/json"))?;
    match (r.status, &page) {
        (404, Some(_)) => return Ok(page),
        (200..300, _) => {}
        // Not the data in the page instead: on some shops its options have other keys.
        _ => return Err(refused(r, "")),
    }
    // A closed shop answers with its password page.
    let Some(v) = json(r).ok().filter(|v| v["variants"].is_array()) else {
        return Ok(page);
    };
    let price = |v: &Value| cost(v).map(|n| n / 100.0);
    let forms = each(&v["variants"]);
    let mut f = Found {
        no: say(&v["id"]),
        name: say(&v["title"]),
        price: price(&v["price"]).unwrap_or(0.0),
        // The answer has no currency; the page says which one this visitor sees.
        currency: iso(doc
            .literal("Shopify.currency")
            .map(|c| say(&c["active"]))
            .unwrap_or_default()
            .as_str()),
        moq: forms
            .iter()
            .filter_map(|x| count(&x["quantity_rule"]["min"]))
            .min()
            .unwrap_or(1),
        images: images(doc.url, each(&v["images"]).into_iter().filter_map(image_of)),
        sold_out: v["available"] == Value::Bool(false),
        ..Found::default()
    };
    let counted =
        |x: &Value| x["inventory_management"].is_string() && x["inventory_policy"] == "deny";
    let forms = forms
        .into_iter()
        .map(|x| Form {
            keys: vec![say(&x["id"])],
            name: say(&x["title"]),
            price: price(&x["price"]),
            stock: match &x["available"] {
                Value::Bool(false) => Some(0),
                _ => count(&x["inventory_quantity"]).filter(|_| counted(x)),
            },
        })
        .collect();
    put_forms(&mut f, forms);
    if let Some(more) = page {
        let (seller, price) = (more.seller.clone(), f.price);
        fill(
            &mut f,
            Found {
                options: vec![],
                ..more
            },
        );
        f.seller = seller;
        f.price = price;
    }
    if f.seller.is_empty() {
        f.seller = say(&v["vendor"]);
    }
    Ok(Some(f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Mock;

    fn html(body: &str) -> Resp {
        Resp {
            status: 200,
            body: body.as_bytes().to_vec(),
            ..Resp::default()
        }
    }

    /// Reads `body` at this address; any other address is not found.
    fn at(url: &str, body: &str) -> Result<Found, Fail> {
        let body = body.to_string();
        read(
            &Mock::new(move |r| {
                assert!(r.public_only, "{}", r.url);
                if r.url.ends_with(".js") {
                    Resp {
                        status: 404,
                        ..Resp::default()
                    }
                } else {
                    html(&body)
                }
            }),
            url,
        )
    }

    fn ld(json: &str) -> String {
        format!(
            "<html><head><title>t</title><script type=\"application/ld+json\">{json}</script></head></html>"
        )
    }

    fn options(f: &Found) -> Vec<(&str, &str, f64, Option<i64>)> {
        f.options
            .iter()
            .map(|o| (o.key.as_str(), o.name.as_str(), o.extra, o.stock))
            .collect()
    }

    #[test]
    fn refuses_addresses_that_are_not_public_pages() {
        for url in [
            "ftp://a.com/x",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://me:pw@a.com/x",
            "https://me@a.com/x",
            "a.com/x",
            "",
        ] {
            let m = Mock::new(|_| html(""));
            assert_eq!(read(&m, url), Err(Fail::Bad), "{url}");
            assert!(m.asked.lock().unwrap().is_empty(), "{url}");
        }
    }

    #[test]
    fn asks_for_the_plain_address_of_known_sites() {
        for (url, asked, no) in [
            (
                "https://m.1688.com/offer/123456.html?spm=a#x",
                "https://detail.1688.com/offer/123456.html",
                "123456",
            ),
            (
                "https://detail.1688.com/x?offerId=77",
                "https://detail.1688.com/offer/77.html",
                "77",
            ),
            (
                "https://ko.aliexpress.com/item/a-mug/1005.html?gps=1",
                "https://ko.aliexpress.com/item/1005.html",
                "1005",
            ),
            (
                "https://www.amazon.co.jp/Mug/dp/b000abcdef/ref=sr_1?psc=1",
                "https://www.amazon.co.jp/dp/B000ABCDEF",
                "B000ABCDEF",
            ),
            (
                "https://www.amazon.com/gp/product/B000ABCDEF",
                "https://www.amazon.com/dp/B000ABCDEF",
                "B000ABCDEF",
            ),
        ] {
            let (u, _, n) = address(url).unwrap();
            assert_eq!((u.as_str(), n.as_deref()), (asked, Some(no)));
        }
    }

    #[test]
    fn reads_json_ld() {
        let f = at(
            "https://a.com/goods/mug?no=9#top",
            &ld(r#"{"@context":"https://schema.org","@graph":[{"@type":"WebSite","name":"A"},{"@type":["Product","Thing"],
                "name":"Mug &amp;amp; <b>lid</b>\u202e","sku":77,"image":[{"@type":"ImageObject","contentUrl":"/1.jpg"},"//img.a.com/2.jpg","data:image/png;base64,AA"],
                "offers":{"@id":"/p#offer"}},{"@type":"Offer","@id":"/p#offer","price":"1,299.50","priceCurrency":"usd","availability":"http://schema.org/OutOfStock",
                "seller":{"@type":"Organization","name":"A Shop"},
                "shippingDetails":{"shippingRate":{"value":"4","currency":"USD"}}}]}"#),
        )
        .unwrap();
        assert_eq!(
            (f.name.as_str(), f.no.as_str(), f.seller.as_str()),
            ("Mug & lid", "77", "A Shop")
        );
        assert_eq!(
            (f.price, f.currency.as_str(), f.local_fee),
            (1299.5, "USD", Some(4.0))
        );
        assert_eq!(
            (f.sold_out, f.ended, f.image_ok, f.moq),
            (true, false, None, 1)
        );
        assert_eq!(f.images, ["https://a.com/1.jpg", "https://img.a.com/2.jpg"]);
        assert_eq!(f.url, "https://a.com/goods/mug?no=9");
    }

    #[test]
    fn reads_the_options_of_a_product_group() {
        let variant = |sku: &str, size: &str, price: f64, state: &str| {
            serde_json::json!({"@type": "Product", "name": format!("Tee {size}"), "sku": sku, "size": size,
                "additionalProperty": [{"name": "TYPE", "value": "short"}],
                "offers": {"price": price, "priceCurrency": "KRW", "availability": format!("https://schema.org/{state}")}})
        };
        let group = |states: [&str; 2]| {
            ld(&serde_json::json!([{"@type": "ProductGroup", "name": "Tee", "productGroupID": "G1",
                "variesBy": ["https://schema.org/size", "TYPE"],
                "hasVariant": [variant("a", "S", 12000.0, states[0]), variant("b", "M", 10000.0, states[1])]}])
            .to_string())
        };
        let f = at("https://a.com/p/1", &group(["InStock", "SoldOut"])).unwrap();
        assert_eq!((f.price, f.no.as_str(), f.sold_out), (10000.0, "G1", false));
        assert_eq!(
            options(&f),
            [
                ("a", "S / short", 2000.0, None),
                ("b", "M / short", 0.0, Some(0))
            ]
        );
        let f = at("https://a.com/p/1", &group(["OutOfStock", "Discontinued"])).unwrap();
        assert_eq!((f.sold_out, f.ended), (true, true));
    }

    #[test]
    fn reads_lists_and_ranges_of_offers() {
        let f = at(
            "https://a.com/p/1",
            &ld(r#"{"@type":"Product","name":"Beans","offers":[
                {"@type":"Offer","sku":"x","name":"Beans - 1 lb","price":19.99,"priceCurrency":"USD","url":"/p?variant=11"},
                {"@type":"Offer","sku":"x","name":"Beans - 2 lb","price":39.98,"priceCurrency":"USD","url":"/p?variant=12"}]}"#),
        )
        .unwrap();
        assert_eq!(
            options(&f),
            [("11", "1 lb", 0.0, None), ("12", "2 lb", 19.99, None)]
        );
        let f = at(
            "https://a.com/p/1",
            &ld(r#"{"@type":"Product","name":"Hoodie","offers":[{"@type":"AggregateOffer","lowPrice":"12.00","highPrice":"20.00","priceCurrency":"EUR"}]}"#),
        )
        .unwrap();
        assert_eq!(
            (f.price, f.currency.as_str(), f.options.len()),
            (12.0, "EUR", 0)
        );
        let f = at(
            "https://a.com/p/1",
            &ld(r#"{"@type":"Product","name":"Cap","offers":{"priceSpecification":[
                {"price":"30","priceType":"https://schema.org/ListPrice","priceCurrency":"USD"},{"price":"18","priceCurrency":"USD"}]}}"#),
        )
        .unwrap();
        assert_eq!(f.price, 18.0);
    }

    #[test]
    fn repairs_broken_json_ld_and_goes_on_without_it() {
        let f = at("https://a.com/p/1", &ld("/* data */ {\"@type\":'Product', name: \"Two\nlines\", offers: {price: .5, priceCurrency: \"USD\",},};")).unwrap();
        assert_eq!((f.name.as_str(), f.price), ("Two lines", 0.5));
        let page = format!(
            "{}<meta property='og:title' content='컵 | 가게'><meta property='og:site_name' content='가게'>\
             <meta property='og:image' content='http://a.com/c.jpg'><meta property='product:price:amount' content='29900'>\
             <meta property='product:sale_price:amount' content='28,400'><meta property='product:price:currency' content='KRW'>\
             <meta property='product:retailer_item_id' content='166496'>",
            ld("{\"@type\":\"Product\",\"name\":")
        );
        let f = at("https://a.com/product/cup/166496/", &page).unwrap();
        assert_eq!(
            (f.name.as_str(), f.seller.as_str(), f.no.as_str()),
            ("컵", "가게", "166496")
        );
        assert_eq!((f.price, f.currency.as_str()), (28400.0, "KRW"));
    }

    #[test]
    fn reads_microdata_of_the_first_product_only() {
        let page = r#"<nav itemscope itemtype="https://schema.org/SiteNavigationElement"><a itemprop="name">Home</a></nav>
            <!-- <div itemscope itemtype="https://schema.org/Product"><b itemprop="name">Old</b></div> -->
            <DIV itemscope itemtype="http://schema.org/Product"><img src=/m.jpg itemprop=image><h1 itemprop="name">Big <i>mug</i></h1>
            <div itemprop="brand" itemscope itemtype="http://schema.org/Brand"><span itemprop="name">B</span></div>
            <p itemprop="offers" itemscope itemtype="http://schema.org/Offer"><span itemprop="price">&euro; 12,50</span>
            <meta itemprop="priceCurrency" content="EUR"><link itemprop="availability" href="http://schema.org/SoldOut"></p></DIV>
            <div itemscope itemtype="http://schema.org/Product"><b itemprop="name">Other</b><b itemprop="price">1</b></div>"#;
        let f = at("https://a.com/shop/big-mug.html", page).unwrap();
        assert_eq!(
            (f.name.as_str(), f.price, f.currency.as_str(), f.sold_out),
            ("Big mug", 12.5, "EUR", true)
        );
        assert_eq!(
            (f.no.as_str(), f.images.as_slice()),
            ("big-mug", ["https://a.com/m.jpg".to_string()].as_slice())
        );
    }

    fn shop(page: &'static str, status: u16, data: Value) -> Result<Found, Fail> {
        let m = Mock::new(move |r| {
            if r.url == "https://a.com/en/products/tea.js" {
                Resp {
                    status,
                    body: data.to_string().into_bytes(),
                    ..Resp::default()
                }
            } else {
                assert_eq!(
                    r.url,
                    "https://a.com/en/collections/all/products/tea?variant=2"
                );
                html(page)
            }
        });
        read(
            &m,
            "https://a.com/en/collections/all/products/tea?variant=2",
        )
    }

    const SHOP: &str = r#"<script>Shopify.shop = "a.myshopify.com"; Shopify.currency = {"active":"KRW","rate":"1365.8"};</script>
        <meta property="og:type" content="product"><meta property="og:title" content="Tea"><meta property="og:site_name" content="A">
        <meta property="og:price:amount" content="9,900"><meta property="og:price:currency" content="KRW">"#;

    #[test]
    fn reads_shopify_data() {
        let variant = |id: i64, title: &str, price: i64, available: bool, policy: &str| {
            serde_json::json!({"id": id, "title": title, "price": price, "available": available, "inventory_quantity": 7,
                "inventory_management": "shopify", "inventory_policy": policy, "quantity_rule": {"min": 2}})
        };
        let data = |variants: Value| serde_json::json!({"id": 5, "title": "Tea", "vendor": "V", "price": 990000, "available": true, "images": ["//cdn.a.com/1.jpg"], "variants": variants});
        let some = serde_json::json!([
            variant(1, "Red", 1090000, true, "deny"),
            variant(2, "Blue", 990000, false, "deny"),
            variant(3, "Green", 990000, true, "continue")
        ]);
        let f = shop(SHOP, 200, data(some)).unwrap();
        assert_eq!(
            (
                f.no.as_str(),
                f.price,
                f.currency.as_str(),
                f.seller.as_str(),
                f.moq
            ),
            ("5", 9900.0, "KRW", "A", 2)
        );
        assert_eq!(
            options(&f),
            [
                ("1", "Red", 1000.0, Some(7)),
                ("2", "Blue", 0.0, Some(0)),
                ("3", "Green", 0.0, None)
            ]
        );
        assert_eq!(
            (f.sold_out, f.images.as_slice()),
            (false, ["https://cdn.a.com/1.jpg".to_string()].as_slice())
        );
        let one = serde_json::json!([variant(1, "Default Title", 990000, true, "deny")]);
        let f = shop(SHOP, 200, data(one)).unwrap();
        assert_eq!((f.options.len(), f.stock), (0, Some(7)));
    }

    #[test]
    fn tells_a_removed_shopify_product_from_a_busy_or_closed_shop() {
        const HOME: &str =
            r#"<script>Shopify.shop = "a.myshopify.com";</script><title>All teas</title>"#;
        const CLOSED: &str = r#"<script>Shopify.shop = "a.myshopify.com";</script><form method="post" action="/password">"#;
        assert_eq!(shop(HOME, 404, Value::Null), Err(Fail::Gone));
        assert_eq!(shop(SHOP, 429, Value::Null), Err(Fail::Rate(60)));
        assert_eq!(
            shop(CLOSED, 200, Value::String("page".into())),
            Err(Fail::Said(LOGIN.into()))
        );
        assert_eq!(shop(SHOP, 404, Value::Null).unwrap().price, 9900.0);
    }

    fn offer(name: &str) -> String {
        format!(
            r#"<html><head><meta charset="gbk"><title>{name} - 阿里巴巴</title></head><script>window.contextPath = "/x";
            window.context=(function(b,d){{return d}})(window.contextPath,{{"result":{{"data":{{
            "productTitle":{{"fields":{{"title":"{name}","unit":"个"}}}},"gallery":{{"fields":{{"subject":"{name}","mainImage":["https://cbu01.alicdn.com/1.jpg"]}}}},
            "shippingServices":{{"fields":{{"freeDeliverFee":false,"freightInfo":{{"skuWeight":{{901:0.2,902:0.2}},"totalCost":3.00}}}}}},
            "Root":{{"fields":{{"dataJson":{{"tempModel":{{"companyName":"某某制品厂"}},
            "orderParamModel":{{"orderParam":{{"beginNum":10,"canBookedAmount":300,"skuParam":{{"skuRangePrices":[{{"price":"2.50","beginAmount":"10"}},{{"price":"2.10","beginAmount":"500"}}]}}}}}},
            "skuModel":{{"skuProps":[{{"prop":"颜色","value":[{{"name":"红色"}},{{"name":"白色"}}]}},{{"prop":"尺码","value":[{{"name":"L"}}]}}],
            "skuInfoMap":{{"白色&gt;L":{{"skuId":902,"canBookCount":0,"discountPrice":"3.00","price":"3.50"}},"红色&gt;L":{{"skuId":901,"canBookCount":300}}}}}}}}}}}}
            }}}}}});</script></html>"#
        )
    }

    #[test]
    fn reads_1688_in_gbk() {
        let body = encoding_rs::GBK.encode(&offer("陶瓷马克杯")).0.into_owned();
        let m = Mock::new(move |_| Resp {
            status: 200,
            body: body.clone(),
            ..Resp::default()
        });
        let f = read(&m, "https://detail.1688.com/offer/861.html").unwrap();
        assert_eq!(
            (f.name.as_str(), f.seller.as_str(), f.no.as_str()),
            ("陶瓷马克杯", "某某制品厂", "861")
        );
        assert_eq!(
            (f.price, f.currency.as_str(), f.moq, f.stock, f.local_fee),
            (2.5, "CNY", 10, Some(300), Some(3.0))
        );
        assert_eq!(
            options(&f),
            [
                ("901", "红色 / L", 0.0, Some(300)),
                ("902", "白色 / L", 0.5, Some(0))
            ]
        );
        assert_eq!(f.images, ["https://cbu01.alicdn.com/1.jpg"]);
    }

    #[test]
    fn believes_the_header_about_the_charset() {
        let body = encoding_rs::EUC_KR.encode("<meta property='og:type' content='product'><meta property='og:title' content='머그컵'>").0.into_owned();
        let headers = std::collections::HashMap::from([(
            "content-type".to_string(),
            "text/html; charset=\"EUC-KR\"".to_string(),
        )]);
        let m = Mock::new(move |_| Resp {
            status: 200,
            headers: headers.clone(),
            body: body.clone(),
        });
        let f = read(&m, "https://a.co.kr/detail.do?goodsNo=31").unwrap();
        assert_eq!(
            (f.name.as_str(), f.no.as_str(), f.price),
            ("머그컵", "31", 0.0)
        );
    }

    #[test]
    fn reads_what_aliexpress_sends() {
        let page = |title: &str| {
            format!(
                r#"<meta property="og:title" content="{title}"/><meta property="og:type" content="product"/><meta property="og:site_name" content="aliexpress."/>
                <script>window._d_c_.DCData = {{"imagePathList":["https://ae01.alicdn.com/1.jpg","https://ae01.alicdn.com/2.jpg"],"name":"ItemDetailResp"}};</script>"#
            )
        };
        let f = at(
            "https://www.aliexpress.com/item/1005.html",
            &page("Mug holder - AliExpress 15"),
        )
        .unwrap();
        assert_eq!(
            (f.name.as_str(), f.no.as_str(), f.seller.as_str()),
            ("Mug holder", "1005", "")
        );
        assert_eq!((f.price, f.currency.as_str(), f.images.len()), (0.0, "", 2));
        assert_eq!(
            at("https://www.aliexpress.com/item/1005.html", &page("")),
            Err(Fail::Gone)
        );
    }

    #[test]
    fn reads_amazon() {
        let page = |rest: &str| {
            format!(
                r#"<div data-content-id="availability"></div><span id="productTitle" class="a"> Steel  Mug </span>{rest}
                <script>var data = {{ 'colorImages': {{ 'initial': A.$.parseJSON('[{{"hiRes":null,"large":"https://m.media-amazon.com/1.jpg"}},{{"hiRes":"https://m.media-amazon.com/2.jpg"}}]')}} }};</script>"#
            )
        };
        let url = "https://www.amazon.com/dp/B000ABCDEF";
        let ways = r#"<a id='sellerProfileTriggerId'>Mug &amp; Co</a><div class="aok-hidden twister-plus-buying-options-price-data">{"desktop_buybox_group_1":[
            {"displayPrice":"$8.50","priceAmount":8.5,"currencySymbol":"$","buyingOptionType":"USED"},
            {"displayPrice":"$14.99","priceAmount":14.99,"currencySymbol":"$","buyingOptionType":"NEW"}]}</div>"#;
        let f = at(url, &page(ways)).unwrap();
        assert_eq!(
            (
                f.name.as_str(),
                f.price,
                f.currency.as_str(),
                f.seller.as_str()
            ),
            ("Steel Mug", 14.99, "USD", "Mug & Co")
        );
        assert_eq!(
            f.images,
            [
                "https://m.media-amazon.com/1.jpg",
                "https://m.media-amazon.com/2.jpg"
            ]
        );
        let shown = r#"<div id="corePrice_feature_div"><span class="a-offscreen">KRW&nbsp;14,898</span></div>"#;
        let f = at(url, &page(shown)).unwrap();
        assert_eq!(
            (f.price, f.currency.as_str(), f.sold_out),
            (14898.0, "KRW", false)
        );
        let f = at(
            url,
            &page(r#"<div id="availability"><span>Currently unavailable.</span></div>"#),
        )
        .unwrap();
        assert_eq!((f.price, f.sold_out), (0.0, true));
    }

    #[test]
    fn says_when_a_page_is_behind_a_wall() {
        for (url, page, word) in [
            (
                "https://item.taobao.com/item.htm?id=1",
                "<script>window._config_ = {\"action\": \"login\", \"url\": \"x/_____tmd_____/y\"}</script>",
                LOGIN,
            ),
            (
                "https://detail.1688.com/offer/1.html",
                "<script>var u = \"/_____tmd_____/punish?x5secdata=1\"</script>",
                CAPTCHA,
            ),
            (
                "https://www.amazon.com/dp/B000ABCDEF",
                "<form action=\"/errors/validateCaptcha\">",
                CAPTCHA,
            ),
        ] {
            assert_eq!(at(url, page), Err(Fail::Said(word.into())), "{url}");
        }
        let answers = |status: u16, body: &'static str| {
            read(
                &Mock::new(move |_| Resp {
                    status,
                    ..html(body)
                }),
                "https://a.com/p/1",
            )
            .unwrap_err()
        };
        assert_eq!(
            answers(
                403,
                "<title>Just a moment...</title><script>window._cf_chl_opt = {}</script>"
            ),
            Fail::Said(CAPTCHA.into())
        );
        assert_eq!(answers(403, ""), Fail::Said(CAPTCHA.into()));
        assert_eq!(answers(401, ""), Fail::Said(LOGIN.into()));
        assert_eq!(
            answers(503, "<form action=\"/errors/validateCaptcha\">"),
            Fail::Said(CAPTCHA.into())
        );
        assert_eq!(answers(404, ""), Fail::Gone);
        assert_eq!(answers(429, ""), Fail::Rate(60));
        assert_eq!(answers(500, ""), Fail::Http(500));
        assert_eq!(answers(0, ""), Fail::Network);
        assert_eq!(answers(200, "<title>About us</title>"), Fail::Bad);
        assert_eq!(
            at(
                "https://detail.1688.com/offer/1.html",
                "<title>404-阿里巴巴</title>"
            ),
            Err(Fail::Gone)
        );
    }

    #[test]
    fn a_captcha_script_does_not_hide_a_product() {
        let page = format!(
            "{}<script src=\"https://static.geetest.com/a.js\"></script>",
            ld(r#"{"@type":"Product","name":"Mug","offers":{"price":3}}"#)
        );
        assert_eq!(at("https://a.com/p/1", &page).unwrap().price, 3.0);
    }

    #[test]
    fn reads_prices_people_write() {
        for (s, n) in [
            ("1,299.50", 1299.5),
            ("US $1,234,567.80", 1234567.8),
            ("1.299,50 €", 1299.5),
            ("Rs. 1,299", 1299.0),
            ("S/.1,299.00", 1299.0),
            (".5", 0.5),
            ("14,900원 ~ 19,900원", 14900.0),
            ("28.50-31.00", 28.5),
        ] {
            assert_eq!(amount(s), Some(n), "{s}");
        }
        assert_eq!(amount("Rs."), None);
    }

    #[test]
    fn cleans_text_from_strangers() {
        for (dirty, shown) in [
            ("a<script>alert(1)</script>b", "a b"),
            ("&lt;img src=x onerror=alert(1)&gt;컵", "컵"),
            ("&amp;lt;b&amp;gt;컵", "컵"),
            (
                "5 < 6 &amp; 7 &unknown; &#x110000;",
                "5 < 6 & 7 &unknown; &#x110000;",
            ),
            ("컵\u{202e}\u{200b}\u{7}\n잔 <img src=", "컵 잔"),
        ] {
            assert_eq!(clean(dirty, 100), shown, "{dirty}");
        }
        assert_eq!(clean("가나다라", 2), "가나");
    }

    #[test]
    fn survives_long_and_broken_pages() {
        let product = "<div itemscope itemtype='x/Product'><h1 itemprop=name>컵</h1><b itemprop=price>5</b></div>";
        let filler: String = (0..20_000)
            .map(|i| format!("<li class='가{i}' data-x=\"<b>\"><a href=/p/{i}>품{i}</a>\n"))
            .collect();
        let started = std::time::Instant::now();
        assert_eq!(
            at("https://a.com/x", &format!("{filler}{product}"))
                .unwrap()
                .price,
            5.0
        );
        for junk in [
            "<a <a ",
            "<!--",
            "<script>",
            "<b itemprop=name>",
            "<a b='",
            "&#",
            "</",
            "<a b=\"<",
            "가<",
            "<script type=ld+json>[[[[</script>",
        ] {
            let page = format!(
                "<div itemscope itemtype='x/Product'>{}",
                junk.repeat(20_000)
            );
            let _ = at("https://a.com/x", &page);
        }
        let page = offer("杯");
        for cut in page.char_indices().map(|(i, _)| i).step_by(7) {
            let _ = at("https://detail.1688.com/offer/1.html", &page[..cut]);
        }
        assert!(started.elapsed().as_secs() < 20);
    }
}
