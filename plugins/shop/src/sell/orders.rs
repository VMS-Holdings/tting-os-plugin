//! Orders: taking them in, joining them to our products and choosing how they are shipped.
use super::ships::{Case, Way, decide, rules, ways};
use super::{Channel, channel, channels, with_shop};
use crate::app::App;
use crate::buyers;
use crate::db;
use crate::jobs;
use crate::link::{Order, OrderLine};
use crate::mall;
use crate::pool::Pool;
use crate::rpc::{Out, Rpc, ids, must, opt, s, said, user};
use crate::util::{ago, day_start, local, new_id, now, today};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

pub fn unfinished(state: &str) -> bool {
    matches!(state, "link" | "buy" | "bought" | "ship")
}

/// Jeju and islands couriers charge more for, by the postal codes of Korea.
fn is_far(zip: &str, address: &str) -> bool {
    let z: String = zip.chars().filter(char::is_ascii_digit).collect();
    let Ok(n) = z.parse::<u32>() else {
        return address.contains("제주");
    };
    z.len() == 5
        && matches!(n,
            63000..=63644 | 40200..=40240 | 15654 | 23008..=23010 | 23100..=23116 | 23124..=23136 | 32133 | 33411 | 52570..=52571 | 53031..=53033
            | 53089..=53104 | 54000 | 56347..=56349 | 57068..=57069 | 58760..=58762 | 58800..=58810 | 58816..=58818 | 58826 | 58832 | 58839..=58841
            | 58843..=58866 | 58953..=58958 | 59102..=59103 | 59106 | 59127 | 59129 | 59137..=59166 | 59421 | 59531 | 59551 | 59563 | 59568 | 59650 | 59766
            | 59781..=59790)
        || address.starts_with("제주")
}

/// The part of an address that can be shown in lists: a city and a district, never a street.
pub fn area_of(address: &str) -> String {
    let east = address.chars().any(|c| ('\u{3040}'..='\u{9fff}').contains(&c) || ('\u{ac00}'..='\u{d7a3}').contains(&c));
    if !east {
        let parts: Vec<&str> = address.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
        return match parts.len() {
            0 | 1 => String::new(),
            n => parts[n - 2..].iter().map(|p| p.trim_matches(|c: char| c.is_ascii_digit() || c == '-' || c == ' ')).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(", "),
        };
    }
    let mut words = address.split_whitespace();
    let first = words.next().unwrap_or_default();
    let first = [
        ("서울", "서울"), ("부산", "부산"), ("대구", "대구"), ("인천", "인천"), ("광주광", "광주"), ("대전", "대전"), ("울산", "울산"), ("세종", "세종"), ("경기", "경기"),
        ("강원", "강원"), ("충청북", "충북"), ("충청남", "충남"), ("전라북", "전북"), ("전북", "전북"), ("전라남", "전남"), ("경상북", "경북"), ("경상남", "경남"), ("제주", "제주"),
    ]
    .iter()
    .find(|(long, _)| first.starts_with(long))
    .map_or(first, |x| x.1);
    let second = words.next().filter(|w| !w.chars().any(|c| c.is_ascii_digit())).unwrap_or_default();
    format!("{first} {second}").trim().to_string()
}

/// A line that has not left yet.
pub struct Waiting {
    pub id: String,
    pub channel: String,
    pub product: Option<String>,
    pub sku: Option<String>,
    pub qty: i64,
    pub amount: f64,
    pub far: bool,
    pub way_by: String,
}

impl Waiting {
    pub fn case<'a>(&'a self, pool: &'a Pool) -> Option<Case<'a>> {
        let p = pool.get(self.product.as_deref()?)?;
        Some(Case {
            pool,
            p,
            sku: self.sku.as_deref().and_then(|id| p.skus.iter().find(|k| k.id == id)),
            channel: &self.channel,
            far: self.far,
            amount: self.amount,
            qty: self.qty,
        })
    }
}

fn waiting_where(c: &Connection, cond: &str, id: &str) -> rusqlite::Result<Vec<Waiting>> {
    db::all(
        c,
        &format!(
            "SELECT l.id, o.channel_id, l.product_id, l.sku_id, l.qty, l.amount, o.far, l.way_by FROM order_lines l JOIN orders o ON o.id = l.order_id WHERE {cond}"
        ),
        [id],
        |r| {
            Ok(Waiting {
                id: r.get(0)?,
                channel: r.get(1)?,
                product: r.get(2)?,
                sku: r.get(3)?,
                qty: r.get(4)?,
                amount: r.get(5)?,
                far: r.get(6)?,
                way_by: r.get(7)?,
            })
        },
    )
}

pub fn waiting(c: &Connection) -> rusqlite::Result<Vec<Waiting>> {
    waiting_where(c, "l.state IN ('buy', 'ship') AND l.track = '' AND ?1 = ''", "")
}

/// Sets the way of a line. A supplier that ships itself needs an order from us; our warehouse does not.
fn put_way(c: &Connection, line: &str, way: &Way, by: &str) -> Out<()> {
    let direct = way.sender == "supplier";
    let n = c.execute(
        "UPDATE order_lines SET way_id = ?2, way_by = ?3, state = ?4, carrier = CASE WHEN ?4 = 'buy' THEN '' ELSE carrier END WHERE id = ?1 AND state IN ('link', 'buy', 'ship') AND track = ''",
        (line, &way.id, by, if direct { "buy" } else { "ship" }),
    )?;
    if n == 0 {
        return Ok(());
    }
    if !direct {
        c.execute("DELETE FROM purchase_lines WHERE line_id = ?1 AND state = 'buy'", [line])?;
    } else if db::count(c, "SELECT count(*) FROM purchase_lines WHERE line_id = ?1", [line])? == 0 {
        super::buys::add(c, Some(line), None)?;
    }
    Ok(())
}

fn decide_line(c: &Connection, pool: &Pool, w: &Waiting) -> Out<bool> {
    let ways = ways(c)?;
    let rules = rules(c)?;
    let Some(way) = w.case(pool).and_then(|x| decide(&rules, &ways, &x)) else {
        return Ok(false);
    };
    let old: Option<String> = db::one(c, "SELECT way_id FROM order_lines WHERE id = ?1", [&w.id], |r| r.get(0))?.flatten();
    put_way(c, &w.id, way, "rule")?;
    Ok(old.as_deref() != Some(&way.id))
}

/// Chooses the way again for every line that has not left, except where a person chose it.
pub fn decide_all(app: &App) -> Out<usize> {
    let mut c = app.db()?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let tx = c.transaction()?;
    let mut n = 0;
    for w in waiting(&tx)? {
        if w.way_by == "rule" && decide_line(&tx, &pool, &w)? {
            n += 1;
        }
    }
    tx.commit()?;
    Ok(n)
}

fn plain(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// An option as shops write it, without what they add: `색상: 검정 / 사이즈: L` and `검정 L 1개` are `검정L`.
fn plain_option(s: &str) -> String {
    let all = plain(&s.split(['/', ',']).map(|part| part.rsplit(':').next().unwrap_or(part)).collect::<String>());
    match all.strip_suffix("1개") {
        Some(rest) if !rest.ends_with(|c: char| c.is_ascii_digit()) => rest.into(),
        _ => all,
    }
}

/// The one product with exactly this name, and its one option with exactly this name.
fn same_name(pool: &Pool, name: &str, option: &str) -> Option<(String, String)> {
    let (name, option) = (plain(name), plain_option(option));
    let mut found = pool.products.iter().filter(|p| !name.is_empty() && plain(&p.name) == name);
    let (Some(p), None) = (found.next(), found.next()) else { return None };
    let mut skus = p.skus.iter().filter(|k| plain_option(&k.name) == option);
    match (skus.next(), skus.next()) {
        (Some(k), None) => Some((p.id.clone(), k.id.clone())),
        _ => None,
    }
}

/// Our product and option for a line of a shop's order.
fn goods_of(c: &Connection, pool: &Pool, ch: &str, l: &OrderLine) -> rusqlite::Result<Option<(String, String)>> {
    let two = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?));
    if !l.variant_ext.is_empty()
        && let Some(x) = db::one(
            c,
            "SELECT l.product_id, s.sku_id FROM listing_skus s JOIN listings l ON l.id = s.listing_id WHERE l.channel_id = ?1 AND s.ext_id = ?2",
            (ch, &l.variant_ext),
            two,
        )?
    {
        return Ok(Some(x));
    }
    if !l.sku.is_empty()
        && let Some(x) = db::one(c, "SELECT product_id, id FROM skus WHERE code = ?1 AND gone = 0", [&l.sku], two)?
    {
        return Ok(Some(x));
    }
    db::one(
        c,
        "SELECT g.product_id, g.sku_id FROM goods_links g JOIN products p ON p.id = g.product_id WHERE g.channel_id = ?1 AND g.given = ?2 AND g.given_option = ?3 AND p.gone = 0",
        (ch, &l.name, &l.option),
        two,
    )
    .map(|x| x.or_else(|| same_name(pool, &l.name, &l.option)))
}

#[derive(Default)]
pub struct Taken {
    pub new: usize,
    pub known: usize,
    pub link: usize,
}

/// Puts a shop's orders in. The same order again only brings what changed: a new address, a cancellation, a shipment.
/// An unpaid order waits until it is paid, unless the shop is set to take it (cash on delivery).
pub fn take(c: &Connection, pool: &Pool, ch: &Channel, list: &[Order], raw: &HashMap<String, Vec<(String, String)>>) -> Out<Taken> {
    let mut t = Taken::default();
    let way_job = jobs::is_on(c, "sell.way")?;
    for o in list {
        let cur = if o.currency.is_empty() { &ch.cur } else { &o.currency };
        let rate = pool.fx.rate(cur).ok_or_else(|| user("error.no_rate"))?;
        let old: Option<String> = db::one(c, "SELECT id FROM orders WHERE channel_id = ?1 AND ext_id = ?2", (&ch.id, &o.ext_id), |r| r.get(0))?;
        let waits = o.unpaid && ch.config["unpaid"] != true;
        if old.is_none() && (waits || o.lines.is_empty() || (o.canceled && o.lines.iter().all(|l| l.sent.is_none()))) {
            continue;
        }
        let far = is_far(&o.zip, &o.address);
        let id = match &old {
            Some(id) => {
                t.known += 1;
                c.execute(
                    "UPDATE orders SET to_name = ?2, to_tel = ?3, zip = ?4, address = ?5, area = ?6, far = ?7, memo = ?8 WHERE id = ?1 AND ?5 <> ''
                       AND buyer_id IN (SELECT id FROM buyers WHERE erased_at IS NULL)",
                    (id, &o.to.name, &o.to.tel, &o.zip, &o.address, area_of(&o.address), far, &o.memo),
                )?;
                id.clone()
            }
            None => {
                t.new += 1;
                let who = if o.buyer.name.is_empty() && o.buyer.tel.is_empty() && o.buyer.ext_id.is_empty() { &o.to } else { &o.buyer };
                let buyer = buyers::find_or_add(c, &ch.id, who, &o.at)?;
                let id = new_id();
                c.execute(
                    "INSERT INTO orders (id, channel_id, ext_id, no, at, buyer_id, currency, rate, to_name, to_tel, zip, address, area, far, memo)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                    rusqlite::params![
                        id, ch.id, o.ext_id, o.no, o.at, buyer, cur, rate, o.to.name, o.to.tel, o.zip, o.address, area_of(&o.address), far, o.memo
                    ],
                )?;
                id
            }
        };
        for l in &o.lines {
            let gone = o.canceled || l.canceled;
            let old: Option<(String, String)> =
                db::one(c, "SELECT id, state FROM order_lines WHERE order_id = ?1 AND ext_id = ?2", (&id, &l.ext_id), |r| Ok((r.get(0)?, r.get(1)?)))?;
            if let Some((line, state)) = old {
                if gone && state != "cancel" {
                    cancel(c, &line)?;
                } else if let Some((carrier, track)) = l.sent.as_ref().filter(|_| unfinished(&state) && state != "link") {
                    fix_cost(c, &line)?;
                    c.execute(
                        "UPDATE order_lines SET state = 'moving', carrier = ?2, track = ?3, sent_at = ?4 WHERE id = ?1",
                        (&line, carrier, track, now()),
                    )?;
                    c.execute("DELETE FROM purchase_lines WHERE line_id = ?1 AND state = 'buy'", [&line])?;
                }
                continue;
            }
            if gone && l.sent.is_none() {
                continue;
            }
            let goods = goods_of(c, pool, &ch.id, l)?;
            let line = new_id();
            let (carrier, track) = l.sent.clone().unwrap_or_default();
            c.execute(
                "INSERT INTO order_lines (id, order_id, ext_id, given, given_option, qty, amount, product_id, sku_id, state, carrier, track, sent_at, raw)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                rusqlite::params![
                    line, id, l.ext_id, l.name, l.option, l.qty.max(1), l.amount * rate, goods.as_ref().map(|g| &g.0), goods.as_ref().map(|g| &g.1),
                    if gone { "cancel" } else if l.sent.is_some() { "moving" } else if goods.is_some() { "ship" } else { "link" },
                    carrier, track, l.sent.as_ref().map(|_| o.at.clone()),
                    raw.get(&l.ext_id).map(|r| json!(r).to_string()).unwrap_or_else(|| "[]".into())
                ],
            )?;
            if goods.is_none() {
                t.link += 1;
            } else if l.sent.is_none() {
                first_way(c, pool, &line, way_job)?;
            }
        }
    }
    Ok(t)
}

/// The way of a line that was just joined to a product: by the rules, or our warehouse when that job is off.
fn first_way(c: &Connection, pool: &Pool, line: &str, by_rules: bool) -> Out<()> {
    for w in waiting_where(c, "l.id = ?1", line)? {
        if by_rules {
            decide_line(c, pool, &w)?;
        } else if let Some(way) = ways(c)?.iter().find(|w| w.sender == "ours") {
            put_way(c, line, way, "rule")?;
        }
    }
    Ok(())
}

pub fn cancel(c: &Connection, line: &str) -> rusqlite::Result<()> {
    c.execute("UPDATE order_lines SET state = 'cancel' WHERE id = ?1", [line])?;
    c.execute("DELETE FROM purchase_lines WHERE line_id = ?1 AND state = 'buy'", [line])?;
    Ok(())
}

/// Fixes what a line cost us, so later prices and rates do not change its profit.
pub fn fix_cost(c: &Connection, line: &str) -> Out<()> {
    let base = db::setting(c, "base")?;
    let fx = crate::fx::Fx::load(c, base.as_str().unwrap_or_default())?;
    let pool = Pool::load(c, fx)?;
    let row: Option<(Option<String>, Option<String>, i64)> =
        db::one(c, "SELECT product_id, sku_id, qty FROM order_lines WHERE id = ?1 AND cost IS NULL", [line], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    if let Some((Some(p), sku, qty)) = row
        && let Some(cost) = pool.get(&p).and_then(|p| pool.cost(p, sku.as_deref()))
    {
        c.execute("UPDATE order_lines SET cost = ?2 WHERE id = ?1", (line, cost * qty as f64))?;
    }
    Ok(())
}

/// Reads new orders of one shop with an API.
fn collect_one(app: &Arc<App>, ch: &Channel) -> Out<Taken> {
    let Some(_hold) = app.hold(&format!("orders.{}", ch.id)) else {
        return Err(user("error.busy"));
    };
    let mut all = Taken::default();
    for _ in 0..40 {
        let c = app.db()?;
        let cursor: Value = db::one(&c, "SELECT cursor FROM channels WHERE id = ?1", [&ch.id], |r| r.get::<_, String>(0))?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null);
        drop(c);
        let read = with_shop(app, ch, |shop| shop.orders(&cursor));
        let mut c = app.db()?;
        let (orders, next, more) = match read {
            Ok(x) => x,
            Err(f) => {
                c.execute("UPDATE channels SET last_at = ?2, error = ?3 WHERE id = ?1", (&ch.id, now(), said(f.key(), &f.detail())))?;
                return Err(f.into());
            }
        };
        let pool = Pool::load(&c, app.fx(&c)?)?;
        let tx = c.transaction()?;
        let t = take(&tx, &pool, ch, &orders, &HashMap::new())?;
        tx.execute("UPDATE channels SET cursor = ?2, last_at = ?3, error = '' WHERE id = ?1", (&ch.id, next.to_string(), now()))?;
        tx.commit()?;
        all.new += t.new;
        all.link += t.link;
        if !more {
            break;
        }
    }
    Ok(all)
}

fn after_orders(app: &Arc<App>, new: usize) -> Out<()> {
    let c = app.db()?;
    if jobs::is_on(&c, "sell.way")? {
        jobs::done(&c, "sell.way", &json!({ "n": new }), "")?;
    }
    if jobs::is_on(&c, "buyers.group")? {
        let n = buyers::pairs_count(app)?;
        jobs::done(&c, "buyers.group", &json!({ "n": n }), "")?;
    }
    Ok(())
}

pub fn collect_all(app: &Arc<App>) -> Rpc {
    let c = app.db()?;
    let list: Vec<Channel> = channels(&c)?.into_iter().filter(|x| x.on && x.api()).collect();
    drop(c);
    let (mut new, mut error) = (0, String::new());
    for ch in &list {
        match collect_one(app, ch) {
            Ok(t) => new += t.new,
            Err(e) => error = e.1,
        }
    }
    after_orders(app, new)?;
    if new > 0 {
        app.host.notify("notice.orders", json!({ "n": new }), "info");
    }
    Ok(json!({ "n": new, "error": error }))
}

fn orders_file(app: &Arc<App>, args: &Value) -> Rpc {
    let table = app.table(args)?;
    let mut c = app.db()?;
    let ch = channel(&c, &must(args, "channel_id")?)?;
    let (orders, raw) = mall::orders(&ch.kind, &table).map_err(user)?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let tx = c.transaction()?;
    let t = take(&tx, &pool, &ch, &orders, &raw.into_iter().collect())?;
    tx.execute("UPDATE channels SET last_at = ?2, error = '' WHERE id = ?1", (&ch.id, now()))?;
    tx.commit()?;
    after_orders(app, t.new)?;
    Ok(json!({ "new": t.new, "known": t.known, "link": t.link }))
}

/// Joins a shop's product name to ours, for this line and every waiting one like it, and for the orders to come.
fn link(app: &App, args: &Value) -> Rpc {
    let (id, product, sku) = (must(args, "id")?, must(args, "product_id")?, must(args, "sku_id")?);
    let mut c = app.db()?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    if !pool.find(&product)?.skus.iter().any(|k| k.id == sku) {
        return Err(user("error.no_product"));
    }
    let tx = c.transaction()?;
    let (ch, given, option): (String, String, String) = db::one(
        &tx,
        "SELECT o.channel_id, l.given, l.given_option FROM order_lines l JOIN orders o ON o.id = l.order_id WHERE l.id = ?1",
        [&id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?
    .ok_or_else(|| user("error.gone"))?;
    tx.execute(
        "INSERT INTO goods_links (channel_id, given, given_option, product_id, sku_id) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (channel_id, given, given_option) DO UPDATE SET product_id = excluded.product_id, sku_id = excluded.sku_id",
        (&ch, &given, &option, &product, &sku),
    )?;
    let same = db::all(
        &tx,
        "SELECT l.id FROM order_lines l JOIN orders o ON o.id = l.order_id WHERE l.state = 'link' AND o.channel_id = ?1 AND l.given = ?2 AND l.given_option = ?3",
        (&ch, &given, &option),
        |r| r.get::<_, String>(0),
    )?;
    let by_rules = jobs::is_on(&tx, "sell.way")?;
    for line in &same {
        tx.execute("UPDATE order_lines SET product_id = ?2, sku_id = ?3 WHERE id = ?1", (line, &product, &sku))?;
        first_way(&tx, &pool, line, by_rules)?;
    }
    tx.commit()?;
    Ok(json!({ "n": same.len() }))
}

/// Order lines between two local days, and older ones that are not finished.
pub fn order_rows(c: &Connection, pool: &Pool, from: &str, to: &str, buyer: Option<&str>) -> rusqlite::Result<Vec<Value>> {
    let ways: HashMap<String, i64> = ways(c)?.into_iter().map(|w| (w.id, w.days)).collect();
    let since = day_start(from).unwrap_or_else(|| ago(chrono::Duration::days(92)));
    let until = chrono::NaiveDate::parse_from_str(to, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.succ_opt())
        .and_then(|d| day_start(&d.format("%Y-%m-%d").to_string()))
        .unwrap_or_else(|| "9999".into());
    db::all(
        c,
        "SELECT l.id, o.no, o.channel_id, o.at, o.area, o.far, o.buyer_id, b.name, b.no, l.given, l.given_option, l.qty, l.amount, l.product_id, l.sku_id, l.state,
           l.way_id, l.way_by, l.carrier, l.track, l.cost, l.in_file, l.detail, c.fee, k.name, k.stock, p.name, u.no, u.state, o.id, l.sent_at
         FROM order_lines l JOIN orders o ON o.id = l.order_id JOIN buyers b ON b.id = o.buyer_id JOIN channels c ON c.id = o.channel_id
           LEFT JOIN skus k ON k.id = l.sku_id LEFT JOIN products p ON p.id = l.product_id LEFT JOIN purchase_lines u ON u.line_id = l.id
         WHERE ((o.at >= ?1 AND o.at < ?2) OR (?3 = '' AND l.state IN ('link', 'buy', 'bought', 'ship'))) AND (?3 = '' OR o.buyer_id = ?3)
         ORDER BY o.at DESC, l.id",
        (&since, &until, buyer.unwrap_or_default()),
        |r| {
            let (product, sku): (Option<String>, Option<String>) = (r.get(13)?, r.get(14)?);
            let (qty, amount): (i64, f64) = (r.get(11)?, r.get(12)?);
            let p = product.as_deref().and_then(|id| pool.get(id));
            let cost = r.get::<_, Option<f64>>(20)?.or_else(|| p.and_then(|p| pool.cost(p, sku.as_deref())).map(|x| x * qty as f64));
            let fee = amount * r.get::<_, f64>(23)? / 100.0;
            let at: String = r.get(3)?;
            let way: Option<String> = r.get(16)?;
            let due = way.as_ref().and_then(|w| ways.get(w)).and_then(|d| crate::util::read_time(&at).map(|t| local(&crate::util::stamp(t + chrono::Duration::days(*d)))));
            Ok(json!({
                "id": r.get::<_, String>(0)?, "no": r.get::<_, String>(1)?, "channel_id": r.get::<_, String>(2)?, "at": local(&at), "area": r.get::<_, String>(4)?,
                "far": r.get::<_, bool>(5)?, "buyer_id": r.get::<_, String>(6)?, "who": buyers::mask_name(&r.get::<_, String>(7)?), "buyer_no": r.get::<_, String>(8)?,
                "given": r.get::<_, String>(9)?, "given_option": r.get::<_, String>(10)?, "qty": qty, "amount": amount, "product_id": product, "sku_id": sku,
                "state": r.get::<_, String>(15)?, "way_id": way, "way_by": r.get::<_, String>(17)?, "carrier": r.get::<_, String>(18)?, "track": r.get::<_, String>(19)?,
                "cost": cost, "fee": fee, "net": cost.map(|x| amount - x - fee), "in_file": r.get::<_, bool>(21)?, "detail": r.get::<_, String>(22)?,
                "option": r.get::<_, Option<String>>(24)?, "stock": r.get::<_, Option<i64>>(25)?, "name": r.get::<_, Option<String>>(26)?,
                "buy_no": r.get::<_, Option<String>>(27)?, "buy_state": r.get::<_, Option<String>>(28)?, "order_id": r.get::<_, String>(29)?,
                "sent_at": r.get::<_, Option<String>>(30)?.as_deref().map(local),
                "supplier_id": p.and_then(|p| pool.offer(p)).map(|o| &o.supplier_id), "due": due.map(|d| d[..10].to_string()),
            }))
        },
    )
}

pub fn call(app: &Arc<App>, method: &str, args: &Value) -> Rpc {
    let list = ids(args);
    match method {
        "orders" => {
            let c = app.db()?;
            let pool = Pool::load(&c, app.fx(&c)?)?;
            Ok(json!(order_rows(&c, &pool, &s(args, "from"), &opt(args, "to").unwrap_or_else(today), None)?))
        }
        "collect" => {
            let one = opt(args, "channel_id");
            app.clone().within(move |app| {
                let Some(id) = one else { return collect_all(app) };
                let c = app.db()?;
                let ch = channel(&c, &id)?;
                drop(c);
                let t = collect_one(app, &ch)?;
                after_orders(app, t.new)?;
                Ok(json!({ "n": t.new, "link": t.link }))
            })
        }
        "orders_file" => orders_file(app, args),
        "link" => link(app, args),
        "way_set" => {
            let mut c = app.db()?;
            let way = must(args, "way_id")?;
            let way = ways(&c)?.into_iter().find(|w| w.id == way).ok_or_else(|| user("error.gone"))?;
            let tx = c.transaction()?;
            for id in &list {
                put_way(&tx, id, &way, "hand")?;
            }
            tx.commit()?;
            Ok(Value::Null)
        }
        "product_way" => {
            let c = app.db()?;
            c.execute("UPDATE products SET way_id = ?2 WHERE id = ?1", (must(args, "product_id")?, opt(args, "way_id")))?;
            drop(c);
            decide_all(app)?;
            Ok(Value::Null)
        }
        "cancel" => {
            let c = app.db()?;
            for id in &list {
                cancel(&c, id)?;
            }
            Ok(Value::Null)
        }
        _ => {
            let c = app.db()?;
            let mut n = 0;
            for id in &list {
                n += c.execute("UPDATE order_lines SET state = 'done', done_at = ?2 WHERE id = ?1 AND state = 'moving'", (id, now()))?;
            }
            Ok(json!({ "n": n }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_only_the_city_of_an_address() {
        assert_eq!(area_of("서울특별시 마포구 월드컵로 12 101동 1203호"), "서울 마포구");
        assert_eq!(area_of("제주특별자치도 제주시 연동 1"), "제주 제주시");
        assert_eq!(area_of("12 Main St, Apt 4, Springfield, IL 62701"), "Springfield, IL");
        assert_eq!(area_of("12 Main St"), "");
    }

    #[test]
    fn knows_far_places() {
        assert!(is_far("63122", "제주특별자치도 제주시"));
        assert!(is_far("40210", "경상북도 울릉군"));
        assert!(!is_far("04001", "서울특별시 마포구"));
        assert!(is_far("", "제주시 연동"));
    }
}
