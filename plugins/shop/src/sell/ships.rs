//! Shipping: ways, the rules that choose one, invoice numbers and telling the shop.
use super::{channel, orders, with_shop};
use crate::app::App;
use crate::db;
use crate::mall;
use crate::pool::{Pool, Product, Sku};
use crate::rpc::{Out, Rpc, ids, int, must, num, opt, s, said, user, yes};
use crate::sheet::{self, Cell};
use crate::util::{digits, new_id, now, today};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Way {
    pub id: String,
    pub code: String,
    pub name: String,
    pub sender: String,
    pub carrier: String,
    pub fee: f64,
    pub free: Option<f64>,
    pub far: Option<f64>,
    pub days: i64,
    pub pack: bool,
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub id: String,
    pub term: String,
    pub value: String,
    pub way_id: String,
    pub on: bool,
}

pub fn ways(c: &Connection) -> rusqlite::Result<Vec<Way>> {
    db::all(c, "SELECT id, code, name, sender, carrier, fee, free, far, days, pack FROM ship_ways WHERE gone = 0 ORDER BY pos", [], |r| {
        Ok(Way {
            id: r.get(0)?,
            code: r.get(1)?,
            name: r.get(2)?,
            sender: r.get(3)?,
            carrier: r.get(4)?,
            fee: r.get(5)?,
            free: r.get(6)?,
            far: r.get(7)?,
            days: r.get(8)?,
            pack: r.get(9)?,
        })
    })
}

pub fn rules(c: &Connection) -> rusqlite::Result<Vec<Rule>> {
    db::all(c, "SELECT id, term, value, way_id, is_on FROM ship_rules ORDER BY term = '', pos", [], |r| {
        Ok(Rule { id: r.get(0)?, term: r.get(1)?, value: r.get(2)?, way_id: r.get(3)?, on: r.get(4)? })
    })
}

pub fn way_rows(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut wait: BTreeMap<String, i64> = BTreeMap::new();
    for (w, n) in db::all(c, "SELECT way_id, count(*) FROM order_lines WHERE state IN ('buy', 'ship') AND way_id IS NOT NULL GROUP BY 1", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        wait.insert(w, n);
    }
    Ok(ways(c)?
        .iter()
        .map(|w| {
            json!({ "id": w.id, "code": w.code, "name": w.name, "sender": w.sender, "carrier": w.carrier, "fee": w.fee, "free": w.free,
                "far": w.far, "days": w.days, "pack": w.pack, "wait": wait.get(&w.id).copied().unwrap_or(0) })
        })
        .collect())
}

pub fn rule_rows(c: &Connection, pool: &Pool) -> Out<Vec<Value>> {
    let rules = rules(c)?;
    let ways = ways(c)?;
    let mut hits: BTreeMap<String, i64> = BTreeMap::new();
    for l in orders::waiting(c)? {
        if let Some(case) = l.case(pool)
            && case.p.way_id.is_none()
            && let Some(r) = rule_for(&rules, &ways, &case)
        {
            *hits.entry(r.id.clone()).or_default() += 1;
        }
    }
    Ok(rules
        .iter()
        .map(|r| json!({ "id": r.id, "term": r.term, "value": r.value, "way_id": r.way_id, "on": r.on, "hits": hits.get(&r.id).copied().unwrap_or(0) }))
        .collect())
}

/// The ways and rules a new shop starts with.
pub fn seed(c: &Connection, base: &str, courier: &str) -> rusqlite::Result<()> {
    if db::count(c, "SELECT count(*) FROM ship_ways", [])? > 0 {
        return Ok(());
    }
    let won = base == "KRW";
    let fee = |n: f64| if won { n } else { 0.0 };
    let mut made = vec![];
    for (n, (code, sender, carrier, cost, free, far, days, pack)) in [
        ("direct", "supplier", "", fee(3000.0), None, Some(fee(3000.0)), 2, false),
        ("ours", "ours", courier, fee(3000.0), won.then_some(50000.0), Some(fee(3000.0)), 1, true),
        ("self", "ours", "self", fee(5000.0), None, None, 3, true),
    ]
    .into_iter()
    .enumerate()
    {
        let id = new_id();
        c.execute(
            "INSERT INTO ship_ways (id, code, sender, carrier, fee, free, far, days, pack, pos) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![id, code, sender, carrier, cost, free, far, days, pack, n as i64],
        )?;
        made.push(id);
    }
    for (n, (term, value, way)) in [("stock", "y", 1), ("send", "direct", 0), ("", "", 1)].into_iter().enumerate() {
        c.execute(
            "INSERT INTO ship_rules (id, pos, term, value, way_id) VALUES (?1, ?2, ?3, ?4, ?5)",
            (new_id(), n as i64, term, value, &made[way]),
        )?;
    }
    Ok(())
}

/// One order line, as the rules see it.
pub struct Case<'a> {
    pub pool: &'a Pool,
    pub p: &'a Product,
    pub sku: Option<&'a Sku>,
    pub channel: &'a str,
    pub far: bool,
    pub amount: f64,
    pub qty: i64,
}

fn fits(r: &Rule, x: &Case<'_>) -> bool {
    match r.term.as_str() {
        "" => true,
        "stock" => x.sku.is_some_and(|k| k.stock >= x.qty) == (r.value == "y"),
        "send" => x.pool.supplier_of(x.p).is_some_and(|v| v.send == r.value),
        "channel" => x.channel == r.value,
        "place" => x.far == (r.value == "far"),
        "amount" => x.amount >= r.value.parse().unwrap_or(f64::MAX),
        _ => false,
    }
}

/// A way without a far fee does not go to far places.
fn goes(ways: &[Way], id: &str, x: &Case<'_>) -> bool {
    ways.iter().any(|w| w.id == id && (!x.far || w.far.is_some()))
}

fn rule_for<'a>(rules: &'a [Rule], ways: &[Way], x: &Case<'_>) -> Option<&'a Rule> {
    rules
        .iter()
        .find(|r| r.on && fits(r, x) && goes(ways, &r.way_id, x))
        .or_else(|| rules.iter().find(|r| r.term.is_empty()))
}

/// What the product says goes before the rules.
pub fn decide<'a>(rules: &[Rule], ways: &'a [Way], x: &Case<'_>) -> Option<&'a Way> {
    let own = x.p.way_id.as_deref().filter(|id| goes(ways, id, x));
    let id = own.or_else(|| rule_for(rules, ways, x).map(|r| r.way_id.as_str()))?;
    ways.iter().find(|w| w.id == id).or(ways.first())
}

fn way_save(app: &App, args: &Value) -> Rpc {
    let id = opt(args, "id");
    let c = app.db()?;
    let sender = if s(args, "sender") == "supplier" { "supplier" } else { "ours" };
    let some = |k: &str| args[k].as_f64().filter(|v| *v >= 0.0);
    // A way that came with the plugin keeps its code while its name is left as it was.
    let code: String = match &id {
        Some(id) => db::one(&c, "SELECT code FROM ship_ways WHERE id = ?1", [id], |r| r.get(0))?.unwrap_or_default(),
        None => String::new(),
    };
    let mut name = s(args, "name");
    if !code.is_empty() && name == app.t(&format!("way.{code}"), &[]) {
        name = String::new();
    }
    if name.is_empty() && code.is_empty() {
        return Err(user("error.need_name"));
    }
    let id = id.unwrap_or_else(new_id);
    let pos = db::count(&c, "SELECT count(*) FROM ship_ways", [])?;
    c.execute(
        "INSERT INTO ship_ways (id, name, sender, carrier, fee, free, far, days, pack, pos) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, sender = excluded.sender, carrier = excluded.carrier, fee = excluded.fee, free = excluded.free,
           far = excluded.far, days = excluded.days, pack = excluded.pack",
        rusqlite::params![id, name, sender, s(args, "carrier"), num(args, "fee").max(0.0), some("free"), some("far"), int(args, "days").clamp(0, 60), yes(args, "pack"), pos],
    )?;
    Ok(json!({ "id": id }))
}

fn way_remove(app: &App, args: &Value) -> Rpc {
    let id = must(args, "id")?;
    let c = app.db()?;
    if db::count(&c, "SELECT count(*) FROM ship_rules WHERE way_id = ?1", [&id])? > 0 {
        return Err(user("error.way_used"));
    }
    if db::count(&c, "SELECT count(*) FROM ship_ways WHERE gone = 0", [])? <= 1 {
        return Err(user("error.last_way"));
    }
    c.execute("UPDATE products SET way_id = NULL WHERE way_id = ?1", [&id])?;
    c.execute("UPDATE ship_ways SET gone = 1 WHERE id = ?1", [&id])?;
    Ok(Value::Null)
}

fn rule_save(app: &App, args: &Value) -> Rpc {
    let c = app.db()?;
    let way = must(args, "way_id")?;
    let (term, value) = (s(args, "term"), s(args, "value"));
    let last = match opt(args, "id") {
        Some(id) => db::one(&c, "SELECT term = '' FROM ship_rules WHERE id = ?1", [&id], |r| r.get::<_, bool>(0))?.unwrap_or(false),
        None => false,
    };
    if !last {
        let ok = match term.as_str() {
            "stock" => ["y", "n"].contains(&value.as_str()),
            "send" => ["direct", "ours"].contains(&value.as_str()),
            "place" => ["home", "far"].contains(&value.as_str()),
            "channel" => channel(&c, &value).is_ok(),
            "amount" => value.parse::<f64>().is_ok_and(|v| v > 0.0),
            _ => false,
        };
        if !ok {
            return Err(user("error.need_term"));
        }
    }
    match opt(args, "id") {
        Some(id) if last => c.execute("UPDATE ship_rules SET way_id = ?2 WHERE id = ?1", (&id, &way))?,
        Some(id) => c.execute("UPDATE ship_rules SET term = ?2, value = ?3, way_id = ?4 WHERE id = ?1", (&id, &term, &value, &way))?,
        None => {
            c.execute("UPDATE ship_rules SET pos = pos + 1", [])?;
            c.execute("INSERT INTO ship_rules (id, pos, term, value, way_id) VALUES (?1, 0, ?2, ?3, ?4)", (new_id(), &term, &value, &way))?
        }
    };
    Ok(Value::Null)
}

fn rule_move(app: &App, args: &Value) -> Rpc {
    let mut c = app.db()?;
    let tx = c.transaction()?;
    let mut order: Vec<String> = rules(&tx)?.into_iter().filter(|r| !r.term.is_empty()).map(|r| r.id).collect();
    let id = must(args, "id")?;
    if let Some(at) = order.iter().position(|x| *x == id) {
        let to = (at as i64 + int(args, "by").signum()).clamp(0, order.len() as i64 - 1) as usize;
        order.swap(at, to);
    }
    for (n, id) in order.iter().enumerate() {
        tx.execute("UPDATE ship_rules SET pos = ?2 WHERE id = ?1", (id, n as i64))?;
    }
    tx.commit()?;
    Ok(Value::Null)
}

/// The courier's name as people and shops write it. `self`: brought by ourselves.
fn courier(app: &App, carrier: &str) -> String {
    if carrier == "self" { app.t("carrier.self", &[]) } else { carrier.to_string() }
}

/// Shop, order, and the courier with its number: one parcel.
type Parcel = (String, String, String);

/// Tells the shops about shipments. Shops without an API get a file.
fn send(app: &Arc<App>, list: &[String]) -> Rpc {
    let c = app.db()?;
    let mut groups: BTreeMap<Parcel, Vec<(String, String, i64)>> = BTreeMap::new();
    let mut channels = BTreeMap::new();
    let (mut skipped, mut sent, mut failed, mut error) = (0, 0, 0, String::new());
    let mut file: BTreeMap<String, usize> = BTreeMap::new();
    for id in list {
        let row = db::one(
            &c,
            "SELECT o.id, o.ext_id, o.channel_id, l.ext_id, l.qty, l.carrier, l.track, l.state, coalesce(w.carrier, '') FROM order_lines l
             JOIN orders o ON o.id = l.order_id LEFT JOIN ship_ways w ON w.id = l.way_id WHERE l.id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                ))
            },
        )?;
        let Some((order, ch, line, qty, carrier, track, state, way_carrier)) = row else { continue };
        let carrier = if carrier.is_empty() { way_carrier } else { carrier };
        if state != "ship" || (track.is_empty() && carrier != "self") || carrier.is_empty() {
            skipped += 1;
            continue;
        }
        c.execute("UPDATE order_lines SET carrier = ?2 WHERE id = ?1", (id, &carrier))?;
        let ch = channels.entry(ch.clone()).or_insert(channel(&c, &ch)?).clone();
        if ch.api() {
            groups.entry((ch.id.clone(), order, format!("{carrier}\n{track}"))).or_default().push((id.clone(), line, qty));
        } else {
            moved(&c, id, true)?;
            *file.entry(ch.id).or_default() += 1;
        }
    }
    drop(c);
    for ((ch, order, by), lines) in groups {
        let (carrier, track) = by.split_once('\n').unwrap_or_default();
        let what: Vec<(String, i64)> = lines.iter().map(|l| (l.1.clone(), l.2)).collect();
        let name = courier(app, carrier);
        let r = with_shop(app, &channels[&ch], |shop| shop.send(&order, &what, &name, track));
        let c = app.db()?;
        for (id, _, _) in &lines {
            match &r {
                Ok(()) => {
                    moved(&c, id, false)?;
                    sent += 1;
                }
                Err(f) => {
                    error = said(f.key(), &f.detail());
                    c.execute("UPDATE order_lines SET detail = ?2 WHERE id = ?1", (id, &error))?;
                    failed += 1;
                }
            }
        }
    }
    super::settle_later(app);
    Ok(json!({ "sent": sent, "failed": failed, "error": error, "skipped": skipped,
        "file": file.iter().map(|(id, n)| json!({ "channel_id": id, "n": n })).collect::<Vec<_>>() }))
}

/// The line left: warehouse stock goes down and its cost is fixed.
fn moved(c: &Connection, id: &str, in_file: bool) -> Out<()> {
    let ours: Option<(String, i64)> = db::one(
        c,
        "SELECT l.sku_id, l.qty FROM order_lines l JOIN ship_ways w ON w.id = l.way_id WHERE l.id = ?1 AND w.sender = 'ours' AND l.sku_id IS NOT NULL",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if let Some((sku, qty)) = ours {
        c.execute("UPDATE skus SET stock = max(0, stock - ?2) WHERE id = ?1", (sku, qty))?;
    }
    orders::fix_cost(c, id)?;
    c.execute(
        "UPDATE order_lines SET state = 'moving', sent_at = ?2, in_file = ?3, detail = '' WHERE id = ?1",
        (id, now(), in_file),
    )?;
    Ok(())
}

/// The file a shop takes for sent orders: these lines, or every one not saved yet.
fn sent_file(app: &App, args: &Value) -> Rpc {
    let c = app.db()?;
    let ch = channel(&c, &must(args, "channel_id")?)?;
    let only = ids(args);
    let rows: Vec<(String, mall::SentRow)> = db::all(
        &c,
        "SELECT l.id, o.no, l.ext_id, l.carrier, l.track, l.raw FROM order_lines l JOIN orders o ON o.id = l.order_id
         WHERE o.channel_id = ?1 AND l.state IN ('moving', 'done') AND (l.in_file = 1 OR ?2) ORDER BY o.at",
        (&ch.id, !only.is_empty()),
        |r| {
            Ok((
                r.get(0)?,
                mall::SentRow {
                    order_no: r.get(1)?,
                    line_ext: r.get(2)?,
                    courier: r.get(3)?,
                    number: r.get(4)?,
                    raw: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
                },
            ))
        },
    )?
    .into_iter()
    .filter(|(id, _)| only.is_empty() || only.contains(id))
    .map(|(id, mut r)| {
        r.courier = courier(app, &r.courier);
        (id, r)
    })
    .collect();
    if rows.is_empty() {
        return Err(user("error.nothing_to_save"));
    }
    let list: Vec<mall::SentRow> = rows.iter().map(|r| r.1.clone()).collect();
    let out = mall::sent_file(&ch.kind, &list).told(&ch.kind, "sheet.sent", |k| app.t(k, &[]));
    let (path, file) = app.out_file(&format!("{}_{}_{}.xlsx", app.t("sheet.sent", &[]), ch.name, today().replace('-', "")))?;
    sheet::write(&path, &out.sheet, &out.head, &out.rows).map_err(user)?;
    for (id, _) in &rows {
        c.execute("UPDATE order_lines SET in_file = 0 WHERE id = ?1", [id])?;
    }
    Ok(json!({ "file": file, "n": rows.len() }))
}

/// Invoice numbers from a courier's or a supplier's file, joined by order or purchase number.
fn invoice_file(app: &App, args: &Value) -> Rpc {
    let table = app.table(args)?;
    let found = mall::invoices(&table).map_err(user)?;
    let mut c = app.db()?;
    let tx = c.transaction()?;
    let (mut put, mut known, mut missed) = (0, 0, 0);
    for (no, carrier, track) in found {
        if track.trim().is_empty() {
            continue;
        }
        let lines = db::all(
            &tx,
            "SELECT l.id, l.state IN ('bought', 'ship') AND l.track = '' FROM order_lines l JOIN orders o ON o.id = l.order_id LEFT JOIN purchase_lines b ON b.line_id = l.id
             WHERE l.state NOT IN ('link', 'cancel') AND (o.no = ?1 OR l.ext_id = ?1 OR b.no = ?1)",
            [no.trim()],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )?;
        if lines.is_empty() {
            missed += 1;
        }
        for (id, waits) in lines {
            if waits {
                put_track(&tx, &id, carrier.trim(), track.trim())?;
                put += 1;
            } else {
                known += 1;
            }
        }
    }
    tx.commit()?;
    Ok(json!({ "n": put, "known": known, "missed": missed }))
}

/// An invoice number for a line. One that waited for the supplier can now be sent to the shop.
pub fn put_track(c: &Connection, line: &str, carrier: &str, track: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE order_lines SET carrier = CASE WHEN ?2 = '' THEN carrier ELSE ?2 END, track = ?3, detail = '',
           state = CASE WHEN state = 'bought' AND ?3 <> '' THEN 'ship' ELSE state END WHERE id = ?1 AND state IN ('bought', 'ship')",
        (line, carrier, track),
    )?;
    if !track.is_empty() {
        c.execute("UPDATE purchase_lines SET state = 'in', in_at = ?2 WHERE line_id = ?1 AND state = 'bought'", (line, now()))?;
    }
    Ok(())
}

/// The file for the courier's pick-up: lines that leave our warehouse and have no number yet.
fn courier_file(app: &App, args: &Value) -> Rpc {
    let c = app.db()?;
    let only = ids(args);
    let mut packs: BTreeMap<(String, String), Vec<Cell>> = BTreeMap::new();
    let mut order = vec![];
    for (id, no, name, tel, zip, address, memo, goods, option, qty, carrier) in db::all(
        &c,
        "SELECT l.id, o.no, o.to_name, o.to_tel, o.zip, o.address, o.memo, coalesce(p.name, l.given), coalesce(k.name, l.given_option), l.qty,
           CASE WHEN l.carrier = '' THEN w.carrier ELSE l.carrier END
         FROM order_lines l JOIN orders o ON o.id = l.order_id JOIN ship_ways w ON w.id = l.way_id LEFT JOIN products p ON p.id = l.product_id LEFT JOIN skus k ON k.id = l.sku_id
         WHERE l.state = 'ship' AND l.track = '' AND w.sender = 'ours' ORDER BY o.at",
        [],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, String>(10)?,
            ))
        },
    )? {
        if (!only.is_empty() && !only.contains(&id)) || carrier == "self" {
            continue;
        }
        let what = [goods, option].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" ");
        let key = (no.clone(), digits(&tel) + &address);
        match packs.get_mut(&key) {
            Some(row) => {
                if let (Cell::Text(t), n) = (&row[6].clone(), &mut row[7].clone()) {
                    row[6] = Cell::Text(format!("{t}, {what} x{qty}"));
                    if let Cell::Number(m) = n {
                        row[7] = Cell::Number(*m + qty as f64);
                    }
                }
            }
            None => {
                order.push(key.clone());
                packs.insert(
                    key,
                    vec![Cell::Text(no), Cell::Text(name), Cell::Text(tel), Cell::Text(zip), Cell::Text(address), Cell::Text(memo), Cell::Text(format!("{what} x{qty}")), Cell::Number(qty as f64)],
                );
            }
        }
    }
    if order.is_empty() {
        return Err(user("error.nothing_to_save"));
    }
    let head: Vec<String> = ["order_no", "to_name", "to_tel", "zip", "address", "memo", "goods", "qty"].iter().map(|k| app.t(&format!("sheet.ship.{k}"), &[])).collect();
    let rows: Vec<Vec<Cell>> = order.iter().filter_map(|k| packs.remove(k)).collect();
    let (path, file) = app.out_file(&format!("{}_{}.xlsx", app.t("sheet.ship.file", &[]), today().replace('-', "")))?;
    sheet::write(&path, &app.t("sheet.ship.file", &[]), &head, &rows).map_err(user)?;
    Ok(json!({ "file": file, "n": rows.len() }))
}

pub fn call(app: &Arc<App>, method: &str, args: &Value) -> Rpc {
    match method {
        "track_set" => {
            let c = app.db()?;
            for id in ids(args) {
                match args["track"].as_str() {
                    Some(t) => put_track(&c, &id, &s(args, "carrier"), t.trim())?,
                    None => {
                        c.execute("UPDATE order_lines SET carrier = ?2 WHERE id = ?1 AND state = 'ship'", (&id, s(args, "carrier")))?;
                    }
                }
            }
            Ok(Value::Null)
        }
        "send" => {
            let list = ids(args);
            app.clone().within(move |app| send(app, &list))
        }
        "sent_file" => sent_file(app, args),
        "invoice_file" => invoice_file(app, args),
        "courier_file" => courier_file(app, args),
        "way_save" => way_save(app, args),
        "way_remove" => way_remove(app, args),
        "rule_save" => rule_save(app, args),
        "rule_move" => rule_move(app, args),
        "rule_remove" => {
            let c = app.db()?;
            c.execute("DELETE FROM ship_rules WHERE id = ?1 AND term <> ''", [must(args, "id")?])?;
            Ok(Value::Null)
        }
        "rule_on" => {
            let c = app.db()?;
            c.execute("UPDATE ship_rules SET is_on = ?2 WHERE id = ?1 AND term <> ''", (must(args, "id")?, yes(args, "on")))?;
            Ok(Value::Null)
        }
        _ => Ok(json!({ "n": orders::decide_all(app)? })),
    }
}
