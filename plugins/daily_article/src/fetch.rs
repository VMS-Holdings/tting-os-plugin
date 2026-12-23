use crate::store::{Source, now, url_id};
use crate::text::{clip, domain};
use chrono::{DateTime, Utc};
use scraper::{ElementRef, Html, Selector};
use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

const MAX_BODY: u64 = 8 * 1024 * 1024;
const MAX_TEXT: usize = 20_000;
pub const FEED_TEXT_MIN: usize = 800;
const FEED_PATHS: [&str; 5] = ["/feed", "/rss.xml", "/atom.xml", "/index.xml", "/feed.xml"];
const SKIP_ANCESTORS: [&str; 7] = [
    "nav", "aside", "footer", "header", "form", "script", "style",
];

#[derive(Clone, Debug)]
pub struct Page {
    pub url: String,
    pub content_type: String,
    pub body: String,
}

/// Opens one address: [`get`] or [`probe`] in the plugin, a table of made-up pages in tests.
pub type Get<'a> = &'a (dyn Fn(&str) -> Result<Page, String> + Sync);

pub struct Candidate {
    pub id: String,
    pub source_id: String,
    pub url: String,
    pub title: String,
    pub published: Option<DateTime<Utc>>,
    pub text: Option<String>,
}

fn agent(cell: &'static OnceLock<ureq::Agent>, connect: u64, total: u64) -> &'static ureq::Agent {
    cell.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(connect))
            .timeout(Duration::from_secs(total))
            .user_agent("Mozilla/5.0 (compatible; tting-task-manager daily_article; +https://github.com/VMS-Holdings/tting-task-manager-plugin)")
            .build()
    })
}

pub fn get(url: &str) -> Result<Page, String> {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    read(agent(&AGENT, 10, 30), url)
}

/// [`get`] with a shorter wait, for checking many suggested addresses at once.
pub fn probe(url: &str) -> Result<Page, String> {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    read(agent(&AGENT, 8, 15), url)
}

fn read(agent: &ureq::Agent, url: &str) -> Result<Page, String> {
    let resp = agent.get(url).call().map_err(|e| format!("{url}: {e}"))?;
    let final_url = resp.get_url().to_string();
    let content_type = resp.content_type().to_ascii_lowercase();
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(MAX_BODY)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(Page {
        url: final_url,
        content_type,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

pub fn resolve(base: &str, href: &str) -> Option<String> {
    let url = url::Url::parse(base).ok()?.join(href.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.to_string())
}

pub fn is_feed(page: &Page) -> bool {
    let head: String = page
        .body
        .trim_start()
        .chars()
        .take(600)
        .collect::<String>()
        .to_ascii_lowercase();
    page.content_type.contains("rss")
        || page.content_type.contains("atom")
        || page.content_type.contains("feed+json")
        || ((head.starts_with("<?xml") || head.starts_with("<rss") || head.starts_with("<feed"))
            && (head.contains("<rss") || head.contains("<feed") || head.contains("<rdf")))
        || (head.starts_with('{') && head.contains("jsonfeed.org"))
}

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("static selector")
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn meta(doc: &Html, key: &str) -> Option<String> {
    let s = sel(&format!("meta[property=\"{key}\"], meta[name=\"{key}\"]"));
    doc.select(&s)
        .find_map(|m| m.value().attr("content"))
        .map(squash)
        .filter(|v| !v.is_empty())
}

pub fn page_title(doc: &Html) -> String {
    meta(doc, "og:title")
        .or_else(|| {
            doc.select(&sel("title"))
                .next()
                .map(|t| squash(&t.text().collect::<String>()))
        })
        .or_else(|| {
            doc.select(&sel("h1"))
                .next()
                .map(|t| squash(&t.text().collect::<String>()))
        })
        .unwrap_or_default()
}

fn skipped(el: &ElementRef, blocks: &[&str]) -> bool {
    el.ancestors()
        .filter_map(|n| n.value().as_element())
        .any(|e| SKIP_ANCESTORS.contains(&e.name()) || blocks.contains(&e.name()))
}

fn text_blocks(root: ElementRef) -> Vec<String> {
    const BLOCKS: [&str; 9] = [
        "p",
        "h1",
        "h2",
        "h3",
        "h4",
        "li",
        "pre",
        "blockquote",
        "figcaption",
    ];
    let s = sel(&BLOCKS.join(","));
    root.select(&s)
        .filter(|el| !skipped(el, &BLOCKS))
        .map(|el| {
            let raw: String = el.text().collect();
            let t = if el.value().name() == "pre" {
                raw.trim().to_string()
            } else {
                squash(&raw)
            };
            match el.value().name() {
                "h1" | "h2" | "h3" | "h4" => format!("## {t}"),
                "li" => format!("- {t}"),
                _ => t,
            }
        })
        .filter(|t| t.trim_start_matches(['#', '-', ' ']).chars().count() > 1)
        .collect()
}

fn text_len(blocks: &[String]) -> usize {
    blocks.iter().map(|b| b.chars().count()).sum()
}

/// Main text of an article page: `article`, then `main`, then the element holding the most paragraph text.
pub fn extract(html: &str) -> (String, String) {
    let doc = Html::parse_document(html);
    let title = page_title(&doc);
    let mut best: Vec<String> = Vec::new();
    for s in ["article", "main", "[role=main]"] {
        for el in doc.select(&sel(s)) {
            let blocks = text_blocks(el);
            if text_len(&blocks) > text_len(&best) {
                best = blocks;
            }
        }
        if text_len(&best) >= 500 {
            break;
        }
    }
    if text_len(&best) < 500 {
        let p = sel("p");
        let mut score: Vec<(usize, ElementRef)> = Vec::new();
        for para in doc.select(&p) {
            if let Some(parent) = para.parent().and_then(ElementRef::wrap) {
                let n = squash(&para.text().collect::<String>()).chars().count();
                match score.iter_mut().find(|(_, e)| e.id() == parent.id()) {
                    Some(entry) => entry.0 += n,
                    None => score.push((n, parent)),
                }
            }
        }
        if let Some((_, el)) = score.into_iter().max_by_key(|(n, _)| *n) {
            let blocks = text_blocks(el);
            if text_len(&blocks) > text_len(&best) {
                best = blocks;
            }
        }
    }
    (title, clip(&best.join("\n\n"), MAX_TEXT))
}

pub fn html_text(fragment: &str) -> String {
    let doc = Html::parse_fragment(fragment);
    let blocks = text_blocks(doc.root_element());
    let text = if blocks.is_empty() {
        squash(&doc.root_element().text().collect::<String>())
    } else {
        blocks.join("\n\n")
    };
    clip(&text, MAX_TEXT)
}

fn single_article(doc: &Html) -> bool {
    meta(doc, "og:type").is_some_and(|t| t == "article") || {
        let articles: Vec<_> = doc.select(&sel("article")).collect();
        articles.len() == 1 && text_len(&text_blocks(articles[0])) >= 1500
    }
}

fn feed_link(doc: &Html, base: &str) -> Option<String> {
    doc.select(&sel("link[rel~=alternate][href]"))
        .find_map(|l| {
            let ty = l
                .value()
                .attr("type")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let ok = [
                "application/rss+xml",
                "application/atom+xml",
                "application/feed+json",
                "application/rdf+xml",
            ]
            .contains(&ty.as_str());
            if ok {
                resolve(base, l.value().attr("href")?)
            } else {
                None
            }
        })
}

fn feed_title(body: &str) -> Option<String> {
    let feed = feed_rs::parser::parse(body.as_bytes()).ok()?;
    feed.title
        .map(|t| squash(&t.content))
        .filter(|t| !t.is_empty())
}

fn source(url: &str, kind: &str, feed_url: Option<String>, title: String) -> Source {
    Source {
        id: url_id(url),
        url: url.to_string(),
        kind: kind.into(),
        feed_url,
        title: if title.is_empty() { domain(url) } else { title },
        added_at: now(),
        checked_at: None,
        error: None,
        last_post_at: None,
    }
}

/// What an address leads to: a feed (the address itself, its `link rel=alternate` or one of the usual feed paths)
/// with the feed's title, or a page (a single post, or a site without a feed) with the page's title.
pub enum Found {
    Feed { feed: Page, title: String },
    Page { title: String },
}

/// Fails only when the address itself cannot be opened.
pub fn find_feed(url: &str, get: Get) -> Result<Found, String> {
    let page = get(url)?;
    if is_feed(&page) {
        let title = feed_title(&page.body).unwrap_or_default();
        return Ok(Found::Feed { feed: page, title });
    }
    let doc = Html::parse_document(&page.body);
    let title = page_title(&doc);
    if single_article(&doc) {
        return Ok(Found::Page { title });
    }
    let guesses = FEED_PATHS.iter().filter_map(|p| resolve(&page.url, p));
    for candidate in feed_link(&doc, &page.url).into_iter().chain(guesses) {
        if let Ok(f) = get(&candidate)
            && is_feed(&f)
        {
            if is_post(url, &page, &f) {
                return Ok(Found::Page { title });
            }
            let title = feed_title(&f.body).unwrap_or(title);
            return Ok(Found::Feed { feed: f, title });
        }
    }
    Ok(Found::Page { title })
}

pub fn detect(url: &str, get: Get) -> Result<Source, String> {
    Ok(match find_feed(url, get)? {
        Found::Feed { feed, title } => source(url, "blog", Some(feed.url), title),
        Found::Page { title } => source(url, "article", None, title),
    })
}

/// A page of a blog that is one of the feed's entries, or reads like a dated post.
fn is_post(url: &str, page: &Page, feed: &Page) -> bool {
    let ids = [url_id(url), url_id(&page.url)];
    let listed = feed_entries(&feed.body, &feed.url, "")
        .is_ok_and(|entries| entries.iter().any(|e| ids.contains(&e.id)));
    listed || (post_path(&page.url) && extract(&page.body).1.chars().count() >= 1500)
}

fn post_path(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    let segments: Vec<&str> = u.path().split('/').filter(|s| !s.is_empty()).collect();
    let dated = segments.windows(2).any(|w| {
        w[0].len() == 4
            && w[0].parse::<u16>().is_ok()
            && w[1].parse::<u8>().is_ok_and(|m| (1..=12).contains(&m))
    });
    let last = segments.last().copied().unwrap_or_default();
    dated || last.ends_with(".html") || (segments.len() >= 2 && last.matches('-').count() >= 2)
}

/// A parsed feed: the site it says it belongs to (its own `link`) and its entries.
pub struct Feed {
    pub link: Option<String>,
    pub entries: Vec<Candidate>,
}

pub fn feed_entries(body: &str, base: &str, source_id: &str) -> Result<Vec<Candidate>, String> {
    parse_feed(body, base, source_id).map(|f| f.entries)
}

pub fn parse_feed(body: &str, base: &str, source_id: &str) -> Result<Feed, String> {
    let feed = feed_rs::parser::parse(body.as_bytes()).map_err(|e| e.to_string())?;
    let link = feed
        .links
        .iter()
        .find(|l| l.rel.as_deref().is_none_or(|r| r == "alternate"))
        .and_then(|l| resolve(base, &l.href));
    let mut out = Vec::new();
    for entry in feed.entries {
        let link = entry
            .links
            .iter()
            .find(|l| l.rel.as_deref().is_none_or(|r| r == "alternate"))
            .or(entry.links.first())
            .map(|l| l.href.clone())
            .or_else(|| entry.id.starts_with("http").then(|| entry.id.clone()));
        let Some(url) = link.and_then(|l| resolve(base, &l)) else {
            continue;
        };
        let html = entry
            .content
            .and_then(|c| c.body)
            .or(entry.summary.map(|s| s.content))
            .unwrap_or_default();
        let text = html_text(&html);
        out.push(Candidate {
            id: url_id(&url),
            source_id: source_id.into(),
            title: entry.title.map(|t| squash(&t.content)).unwrap_or_default(),
            published: entry
                .published
                .or(entry.updated)
                .and_then(|z| DateTime::from_timestamp(z.timestamp().as_second(), 0)),
            text: (text.chars().count() >= FEED_TEXT_MIN).then_some(text),
            url,
        });
    }
    Ok(Feed { link, entries: out })
}

pub fn candidates(source: &Source, get: Get) -> Result<Vec<Candidate>, String> {
    match (source.kind.as_str(), &source.feed_url) {
        ("blog", Some(feed)) => {
            let page = get(feed)?;
            feed_entries(&page.body, &page.url, &source.id)
        }
        _ => Ok(vec![Candidate {
            id: url_id(&source.url),
            source_id: source.id.clone(),
            url: source.url.clone(),
            title: source.title.clone(),
            published: None,
            text: None,
        }]),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const POST: &str = r#"<html><head><title>Site</title><meta property="og:title" content="Real title">
        <link rel="alternate" type="application/rss+xml" href="/feed.xml"></head><body>
        <nav><p>Home About Contact links</p></nav>
        <article><h1>Real title</h1><p>First paragraph of the post with enough words.</p>
        <ul><li><p>Nested item text</p></li></ul><pre>let x = 1;
let y = 2;</pre></article><footer><p>Copyright footer text</p></footer></body></html>"#;

    #[test]
    fn extracts_article_text_without_chrome() {
        let (title, text) = extract(POST);
        assert_eq!(title, "Real title");
        assert!(text.contains("First paragraph"));
        assert!(text.contains("- Nested item text"));
        assert!(text.contains("let x = 1;\nlet y = 2;"));
        assert!(!text.contains("Copyright") && !text.contains("Home About"));
    }

    #[test]
    fn finds_alternate_feed_links() {
        let doc = Html::parse_document(POST);
        assert_eq!(
            feed_link(&doc, "https://blog.dev/2026/post").as_deref(),
            Some("https://blog.dev/feed.xml")
        );
        assert!(!single_article(&doc));
        let og = Html::parse_document(r#"<meta property="og:type" content="article">"#);
        assert!(single_article(&og));
    }

    #[test]
    fn recognizes_post_paths() {
        assert!(post_path(
            "https://blog.rust-lang.org/2026/11/16/enabling-parallel-frontend-on-nightly/"
        ));
        assert!(post_path("https://a.dev/posts/how-we-cut-build-times"));
        assert!(post_path("https://a.dev/notes/2026.html"));
        assert!(!post_path("https://blog.rust-lang.org/"));
        assert!(!post_path("https://a.dev/blog"));
        assert!(!post_path("https://a.dev/tags/rust"));
    }

    #[test]
    fn reads_rss_and_atom_entries() {
        let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Blog</title>
            <item><title>One</title><link>/one</link><pubDate>Mon, 07 Dec 2026 10:00:00 GMT</pubDate><description>short</description></item>
            </channel></rss>"#;
        let page = Page {
            url: "https://blog.dev/rss".into(),
            content_type: "text/xml".into(),
            body: rss.into(),
        };
        assert!(is_feed(&page));
        let items = feed_entries(rss, "https://blog.dev/rss", "s").unwrap();
        assert_eq!(items[0].url, "https://blog.dev/one");
        assert!(items[0].published.is_some() && items[0].text.is_none());
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>A</title><entry><title>Two</title>
            <link rel="alternate" href="https://a.dev/two"/><updated>2026-12-08T00:00:00Z</updated><id>x</id></entry></feed>"#;
        assert_eq!(
            feed_entries(atom, "https://a.dev/atom", "s").unwrap()[0].url,
            "https://a.dev/two"
        );
        assert!(resolve("https://a.dev/x", "javascript:alert(1)").is_none());
    }

    /// Made-up pages by address; any other address fails like a closed site.
    pub fn web(
        pages: &[(&str, &str, &str)],
    ) -> impl Fn(&str) -> Result<Page, String> + Sync + use<> {
        let pages: Vec<(String, String, String)> = pages
            .iter()
            .map(|(u, t, b)| (u.to_string(), t.to_string(), b.to_string()))
            .collect();
        move |url: &str| {
            pages
                .iter()
                .find(|(u, _, _)| u == url)
                .map(|(u, t, b)| Page {
                    url: u.clone(),
                    content_type: t.clone(),
                    body: b.clone(),
                })
                .ok_or_else(|| format!("{url}: 404"))
        }
    }

    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Feed title</title><link>https://site.dev/</link>
        <item><title>One</title><link>https://site.dev/one</link><pubDate>Mon, 07 Dec 2026 10:00:00 GMT</pubDate></item></channel></rss>"#;

    fn found(r: Result<Found, String>) -> (Option<String>, String) {
        match r.unwrap() {
            Found::Feed { feed, title } => (Some(feed.url), title),
            Found::Page { title } => (None, title),
        }
    }

    #[test]
    fn finds_the_feed_the_way_detect_does() {
        let xml = "application/rss+xml";
        let html = "text/html";
        // The address is the feed.
        let get = web(&[("https://site.dev/rss", xml, RSS)]);
        assert_eq!(
            found(find_feed("https://site.dev/rss", &get)),
            (Some("https://site.dev/rss".into()), "Feed title".into())
        );
        // A home page that links its feed.
        let home = r#"<html><head><title>Home</title><link rel="alternate" type="application/rss+xml" href="/rss.xml"></head><body><p>x</p></body></html>"#;
        let get = web(&[
            ("https://site.dev/", html, home),
            ("https://site.dev/rss.xml", xml, RSS),
        ]);
        assert_eq!(
            found(find_feed("https://site.dev/", &get)).0.as_deref(),
            Some("https://site.dev/rss.xml")
        );
        // No link: the usual paths are tried in order.
        let bare = "<html><head><title>Bare</title></head><body><p>x</p></body></html>";
        let get = web(&[
            ("https://site.dev/", html, bare),
            ("https://site.dev/feed.xml", xml, RSS),
        ]);
        assert_eq!(
            found(find_feed("https://site.dev/", &get)).0.as_deref(),
            Some("https://site.dev/feed.xml")
        );
        let source = detect("https://site.dev/", &get).unwrap();
        assert_eq!(
            (source.kind.as_str(), source.feed_url.as_deref()),
            ("blog", Some("https://site.dev/feed.xml"))
        );
        // A site without a feed, a single post, and an address that does not open.
        let get = web(&[("https://site.dev/", html, bare)]);
        assert_eq!(
            found(find_feed("https://site.dev/", &get)),
            (None, "Bare".into())
        );
        let post = r#"<html><head><meta property="og:type" content="article"><title>Post</title></head><body><p>x</p></body></html>"#;
        let get = web(&[
            ("https://site.dev/2026/12/post", html, post),
            ("https://site.dev/feed", xml, RSS),
        ]);
        assert_eq!(
            found(find_feed("https://site.dev/2026/12/post", &get)),
            (None, "Post".into())
        );
        assert!(find_feed("https://gone.dev/", &web(&[])).is_err());
    }

    #[test]
    fn a_feed_says_which_site_it_belongs_to() {
        let feed = parse_feed(RSS, "https://copy.dev/rss", "s").unwrap();
        assert_eq!(feed.link.as_deref(), Some("https://site.dev/"));
        assert_eq!(feed.entries.len(), 1);
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>A</title><link rel="self" href="https://a.dev/atom"/>
            <link rel="alternate" href="https://a.dev/"/><entry><title>Two</title><link href="https://a.dev/two"/><id>x</id></entry></feed>"#;
        assert_eq!(
            parse_feed(atom, "https://a.dev/atom", "s")
                .unwrap()
                .link
                .as_deref(),
            Some("https://a.dev/")
        );
    }
}
