//! What the other sections stand on: the shops, the currency and its rates, how prices are worked out, what runs by itself and how long contacts stay.
use crate::app::App;
use crate::calc::Pricing;
use crate::collect;
use crate::db;
use crate::fx;
use crate::inquiries;
use crate::jobs;
use crate::link::shopify::{self, Shop};
use crate::net::Fail;
use crate::pool::{self, Pool};
use crate::rpc::{Out, Rpc, ids, int, list, must, num, opt, s, user, yes};
use crate::sell;
use crate::sheet::{self, Cell};
use crate::util::{clip, day_start, local, new_id, today};
use crate::{buyers, jobs::JOBS};
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub const METHODS: &[&str] = &[
    "meta", "home", "base_set", "fx_read", "fx_use", "price_set", "keep_set", "job_on", "job_run", "channel_save",
    "channel_check", "channel_remove", "channel_on", "fav_set", "export",
];

const KINDS: [&str; 4] = ["shopify", "naver", "coupang", "sheet"];
/// Shown before a person chooses.
const SHOWN: [&str; 5] = ["CNY", "USD", "JPY", "EUR", "KRW"];

/// Couriers people of a currency's country use most. Any other name can be typed.
fn couriers(base: &str) -> &'static [&'static str] {
    match base {
        "KRW" => &["CJ대한통운", "한진택배", "롯데택배", "로젠택배", "우체국택배", "경동택배", "대신택배", "일양로지스"],
        "JPY" => &["ヤマト運輸", "佐川急便", "日本郵便"],
        "CNY" => &["顺丰速运", "中通快递", "圆通速递", "申通快递", "韵达快递", "京东物流", "EMS"],
        "TWD" => &["黑貓宅急便", "新竹物流", "中華郵政"],
        "EUR" => &["DHL", "DPD", "GLS", "UPS", "Correos", "La Poste", "Chronopost"],
        "GBP" => &["Royal Mail", "Evri", "DPD", "DHL", "UPS"],
        "BRL" => &["Correios", "Jadlog", "Loggi", "Total Express"],
        "MXN" => &["Estafeta", "DHL", "FedEx", "Paquetexpress"],
        "USD" => &["USPS", "UPS", "FedEx", "DHL"],
        _ => &["DHL", "FedEx", "UPS", "EMS"],
    }
}

fn set_base(c: &Connection, base: &str) -> Out<()> {
    db::put_setting(c, "base", &json!(base))?;
    db::put_setting(c, "price", &Pricing::first(base).json())?;
    c.execute("DELETE FROM ship_rules", [])?;
    c.execute("DELETE FROM ship_ways", [])?;
    sell::seed(c, base, couriers(base)[0])?;
    Ok(())
}

/// Amounts are kept in the base currency, so it stays once there are any.
fn locked(c: &Connection) -> rusqlite::Result<bool> {
    Ok(db::count(
        c,
        "SELECT (SELECT count(*) FROM products) + (SELECT count(*) FROM orders) + (SELECT count(*) FROM suppliers WHERE intl_fee > 0)",
        [],
    )? > 0)
}

pub fn first_run(app: &App) -> Out<()> {
    let mut c = app.db()?;
    if db::setting(&c, "base")?.is_null() {
        let tx = c.transaction()?;
        set_base(&tx, fx::of_lang(&app.lang()))?;
        tx.commit()?;
    }
    Ok(())
}

/// In the background after the start: the account's country decides the currency until a person does, and the first rates are read.
pub fn settle(app: &Arc<App>) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Some(country) = app.host.country()
            && let Ok(c) = app.db()
        {
            let _ = db::put_setting(&c, "country", &json!(country));
            let chosen = db::setting(&c, "base_by").is_ok_and(|v| v == "hand");
            if let Some(cur) = fx::of_country(&country)
                && !chosen
                && !locked(&c).unwrap_or(true)
                && app.base(&c).is_ok_and(|b| b != cur)
                && let Err(e) = set_base(&c, cur)
            {
                eprintln!("base: {}", e.1);
            }
        }
        let empty = app.db().and_then(|c| Ok(app.fx(&c)?.day.is_empty())).unwrap_or(false);
        if empty && let Err(e) = jobs::run(&app, "base.fx") {
            eprintln!("base.fx: {}", e.1);
        }
    });
}

fn channel_rows(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    db::all(
        c,
        "SELECT c.id, c.kind, c.name, c.seller, c.currency, c.fee, c.is_on, c.config, c.last_at, c.error, c.detail,
           (SELECT count(*) FROM listings l WHERE l.channel_id = c.id), c.gone FROM channels c ORDER BY c.pos",
        [],
        |r| {
            let kind: String = r.get(1)?;
            Ok(json!({ "id": r.get::<_, String>(0)?, "way": if kind == "shopify" { "api" } else { "file" }, "kind": kind, "name": r.get::<_, String>(2)?,
                "seller": r.get::<_, String>(3)?, "currency": r.get::<_, String>(4)?, "fee": r.get::<_, f64>(5)?, "on": r.get::<_, bool>(6)?,
                "config": serde_json::from_str::<Value>(&r.get::<_, String>(7)?).unwrap_or(Value::Null),
                "last_at": r.get::<_, Option<String>>(8)?.as_deref().map(local), "error": r.get::<_, String>(9)?, "detail": r.get::<_, String>(10)?,
                "goods": r.get::<_, i64>(11)?, "gone": r.get::<_, bool>(12)? }))
        },
    )
}

fn fx_meta(c: &Connection, base: &str) -> Out<Value> {
    let chosen = db::setting(c, "fx.use")?;
    let needed = db::all(c, "SELECT currency FROM suppliers WHERE gone = 0 UNION SELECT currency FROM channels WHERE gone = 0", [], |r| r.get::<_, String>(0))?;
    let used: Map<String, Value> = fx::CURRENCIES
        .iter()
        .filter(|cur| **cur != base)
        .map(|cur| (cur.to_string(), json!(needed.iter().any(|n| n == cur) || chosen[*cur].as_bool().unwrap_or(SHOWN.contains(cur)))))
        .collect();
    let mut days: Vec<(String, Map<String, Value>)> = vec![];
    for (day, cur, rate) in db::all(
        c,
        "SELECT day, cur, rate FROM fx_rates WHERE base = ?1 AND day IN (SELECT DISTINCT day FROM fx_rates WHERE base = ?1 ORDER BY day DESC LIMIT 10) ORDER BY day DESC",
        [base],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?)),
    )? {
        if days.last().is_none_or(|d| d.0 != day) {
            days.push((day, Map::new()));
        }
        if let Some(d) = days.last_mut() {
            d.1.insert(cur, json!(rate));
        }
    }
    let latest = fx::Fx::load(c, base)?;
    let rates: Map<String, Value> = fx::CURRENCIES.iter().filter_map(|cur| latest.rate(cur).map(|r| (cur.to_string(), json!(r)))).collect();
    let source = db::one(c, "SELECT source FROM fx_rates WHERE base = ?1 ORDER BY day DESC LIMIT 1", [base], |r| r.get::<_, String>(0))?;
    Ok(json!({ "at": db::setting(c, "fx.at")?.as_str().map(local), "day": latest.day, "source": source, "use": used, "needed": needed, "rates": rates,
        "days": days.into_iter().map(|(day, rates)| json!({ "day": day, "rates": rates })).collect::<Vec<_>>() }))
}

fn sku_counts(pool: &Pool) -> (usize, usize, usize) {
    let states: Vec<&str> = pool.products.iter().flat_map(|p| p.skus.iter().map(|k| pool.state(p, k))).collect();
    let n = |what: &[&str]| states.iter().filter(|s| what.contains(s)).count();
    (states.len(), n(&["low"]), n(&["out", "end"]))
}

fn meta(app: &App) -> Rpc {
    let c = app.db()?;
    let base = app.base(&c)?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let suppliers = pool::suppliers(&c)?;
    let n = |sql: &str| db::count(&c, sql, []);
    let (_, low, out) = sku_counts(&pool);
    let mut cats: Vec<&str> = pool.products.iter().map(|p| p.cat.as_str()).filter(|x| !x.is_empty()).collect();
    cats.sort_unstable();
    cats.dedup();
    let mut carriers: Vec<String> = couriers(&base).iter().map(|x| x.to_string()).collect();
    for x in db::all(&c, "SELECT DISTINCT carrier FROM ship_ways WHERE carrier NOT IN ('', 'self')", [], |r| r.get::<_, String>(0))? {
        if !carriers.contains(&x) {
            carriers.push(x);
        }
    }
    Ok(json!({
        "today": today(), "lang": app.lang(), "base": base, "base_locked": locked(&c)?, "currencies": fx::CURRENCIES, "country": db::setting(&c, "country")?,
        "fx": fx_meta(&c, &base)?,
        "price": app.pricing(&c)?.json(),
        "keep": { "years": db::setting(&c, "keep")?["years"].as_i64().unwrap_or(5) },
        "channels": channel_rows(&c)?,
        "suppliers": pool::supplier_rows(&pool, &suppliers),
        "sources": collect::source_rows(&c)?,
        "ways": sell::way_rows(&c)?,
        "rules": sell::rule_rows(&c, &pool)?,
        "inlets": inquiries::inlet_rows(&c)?,
        "jobs": jobs::rows(app, &c)?,
        "cats": cats, "carriers": carriers, "fav": db::setting(&c, "fav")?,
        "counts": {
            "finds": n("SELECT count(*) FROM finds WHERE state = 'new'")?,
            "stock": low + out,
            "products": pool.products.len(),
            "listings": sell::uploaded_count(&c)?,
            "orders": n("SELECT count(*) FROM order_lines WHERE state IN ('link', 'buy')")?,
            "buys": n("SELECT count(*) FROM purchase_lines WHERE state = 'buy'")?,
            "invoices": n("SELECT count(*) FROM order_lines WHERE state = 'ship'")?,
            "same": buyers::count(&c)?,
            "asks": n("SELECT count(*) FROM inquiries WHERE state = 'new'")?,
        },
    }))
}

fn home(app: &App) -> Rpc {
    let c = app.db()?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let day = today();
    let since = day_start(&day).unwrap_or_default();
    let mut steps = Map::new();
    for (state, n) in db::all(&c, "SELECT state, count(*) FROM order_lines GROUP BY 1", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        steps.insert(state, json!(n));
    }
    let lines = sell::order_rows(&c, &pool, &day, &day, None)?;
    let of_today: Vec<&Value> = lines.iter().filter(|l| l["at"].as_str().is_some_and(|t| t.starts_with(&day)) && l["state"] != "cancel").collect();
    let n = |sql: &str| db::count(&c, sql, []);
    let mut asks = Map::new();
    for (kind, k) in db::all(&c, "SELECT kind, count(*) FROM inquiries WHERE state = 'new' GROUP BY 1", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        asks.insert(kind, json!(k));
    }
    let (all, low, out) = sku_counts(&pool);
    Ok(json!({
        "orders": of_today.len(),
        "net": of_today.iter().filter_map(|l| l["net"].as_f64()).sum::<f64>(),
        "net_unknown": of_today.iter().filter(|l| l["net"].is_null()).count(),
        "late": db::count(&c, "SELECT count(*) FROM order_lines l JOIN orders o ON o.id = l.order_id WHERE l.state IN ('link', 'buy', 'bought', 'ship') AND o.at < ?1", [&since])?,
        "steps": steps,
        "finds": { "new": n("SELECT count(*) FROM finds WHERE state = 'new'")?, "ask": n("SELECT count(*) FROM finds WHERE state = 'new' AND img = 'ask'")?,
            "same": n("SELECT count(*) FROM finds WHERE state = 'new' AND same_id IS NOT NULL")? },
        "listings": { "on": n("SELECT count(*) FROM listings l JOIN channels c ON c.id = l.channel_id WHERE c.gone = 0 AND l.state = 'on'")?,
            "halt": n("SELECT count(*) FROM listings l JOIN channels c ON c.id = l.channel_id WHERE c.gone = 0 AND l.state IN ('halt', 'off')")?,
            "check": n("SELECT count(*) FROM listings l JOIN channels c ON c.id = l.channel_id WHERE c.gone = 0 AND l.state = 'check'")? },
        "skus": { "all": all, "low": low, "out": out },
        "asks": asks,
        "start": { "channel": n("SELECT count(*) FROM channels WHERE gone = 0")? > 0, "supplier": n("SELECT count(*) FROM suppliers WHERE gone = 0")? > 0,
            "product": !pool.products.is_empty(), "listing": n("SELECT count(*) FROM listings")? > 0, "inlet": n("SELECT count(*) FROM inlets WHERE gone = 0")? > 0 },
    }))
}

/// Shopify is asked with the new key before anything is kept.
fn channel_save(app: &App, args: &Value, keep: bool) -> Rpc {
    let c = app.db()?;
    let old = match opt(args, "id") {
        Some(id) => Some(sell::channel(&c, &id)?),
        None => None,
    };
    let kind = old.as_ref().map(|o| o.kind.clone()).unwrap_or_else(|| s(args, "kind"));
    if !KINDS.contains(&kind.as_str()) {
        return Err(user("error.need_kind"));
    }
    let base = app.base(&c)?;
    let id = old.as_ref().map(|o| o.id.clone()).unwrap_or_else(new_id);
    let typed = &args["values"];
    let (mut name, mut cur) = (s(args, "name"), s(args, "currency"));
    let (mut config, mut detail) = (json!({ "unpaid": yes(typed, "unpaid") }), String::new());
    if kind == "shopify" {
        let was = |k: &str| old.as_ref().map(|o| s(&o.config, k)).unwrap_or_default();
        let store = shopify::domain(&opt(typed, "store").unwrap_or_else(|| was("store"))).map_err(|_| user("error.store"))?;
        if old.is_some() && store != was("store") && db::count(&c, "SELECT count(*) FROM listings WHERE channel_id = ?1 AND ext_id <> ''", [&id])? > 0 {
            return Err(user("error.store_used"));
        }
        let client = opt(typed, "client_id").unwrap_or_else(|| was("client_id"));
        let secret = opt(typed, "client_secret").or_else(|| old.as_ref().and_then(|_| app.host.secret(&format!("channel.{id}.client_secret"))));
        let Some(secret) = secret.filter(|_| !client.is_empty()) else {
            return Err(user("error.need_values"));
        };
        let t = shopify::token(&*app.http, &store, &client, &secret).map_err(|e| if e == Fail::Gone { user("error.store") } else { e.into() })?;
        let about = Shop { http: &*app.http, store: store.clone(), token: t.access }.about()?;
        if !fx::known(&about.currency) {
            return Err(user(format!("error.currency|{}", about.currency)));
        }
        detail = about.missing.join(", ");
        if !keep {
            return Ok(json!({ "name": about.name, "currency": about.currency, "missing": about.missing }));
        }
        if opt(typed, "client_secret").is_some() {
            app.host.set_secret(&format!("channel.{id}.client_secret"), Some(&secret)).map_err(|_| user("error.secret"))?;
        }
        crate::rpc::lock(&app.tokens).remove(&id);
        if name.is_empty() {
            name = about.name;
        }
        cur = about.currency;
        config = json!({ "store": store, "client_id": client, "unpaid": yes(typed, "unpaid") });
    } else if kind != "sheet" {
        cur = "KRW".into();
    }
    if !keep {
        return Ok(Value::Null);
    }
    if name.is_empty() {
        name = app.t(&format!("channel.{kind}"), &[]);
    }
    if !fx::known(&cur) {
        cur = base;
    }
    let first = match kind.as_str() {
        "shopify" => 3.0,
        "naver" => 6.0,
        "coupang" => 11.0,
        _ => 0.0,
    };
    let fee = args["fee"].as_f64().unwrap_or(first).clamp(0.0, 90.0);
    c.execute(
        "INSERT INTO channels (id, kind, name, seller, currency, fee, is_on, config, detail, pos)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, (SELECT coalesce(max(pos), 0) + 1 FROM channels))
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, seller = excluded.seller, currency = excluded.currency, fee = excluded.fee, config = excluded.config,
           detail = excluded.detail, error = ''",
        rusqlite::params![id, kind, clip(&name, 120), clip(&s(args, "seller"), 120), cur, fee, config.to_string(), detail],
    )?;
    drop(c);
    jobs::costs_changed(app)?;
    Ok(json!({ "id": id, "name": name, "missing": detail }))
}

fn channel_remove(app: &App, id: &str) -> Rpc {
    let c = app.db()?;
    let waiting = db::count(
        &c,
        "SELECT count(*) FROM order_lines l JOIN orders o ON o.id = l.order_id WHERE o.channel_id = ?1 AND l.state IN ('link', 'buy', 'bought', 'ship')",
        [id],
    )?;
    if waiting > 0 {
        return Err(user("error.channel_used"));
    }
    c.execute("UPDATE channels SET gone = 1, is_on = 0, config = '{}' WHERE id = ?1", [id])?;
    crate::rpc::lock(&app.tokens).remove(id);
    let _ = app.host.set_secret(&format!("channel.{id}.client_secret"), None);
    Ok(Value::Null)
}

/// The rows a person sees, as a spreadsheet.
fn export(app: &App, args: &Value) -> Rpc {
    let name = must(args, "name")?;
    let head = list(args, "head");
    let rows: Vec<Vec<Cell>> = args["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            r.as_array()
                .into_iter()
                .flatten()
                .map(|v| match v.as_f64() {
                    Some(n) => Cell::Number(n),
                    None => Cell::Text(v.as_str().unwrap_or_default().to_string()),
                })
                .collect()
        })
        .collect();
    let (path, file) = app.out_file(&format!("{name}_{}.xlsx", today().replace('-', "")))?;
    sheet::write(&path, &name, &head, &rows).map_err(user)?;
    Ok(json!({ "file": file }))
}

pub fn call(app: &Arc<App>, method: &str, args: &Value) -> Rpc {
    match method {
        "meta" => meta(app),
        "home" => home(app),
        "base_set" => {
            let cur = must(args, "currency")?;
            if !fx::known(&cur) {
                return Err(user("error.need_currency"));
            }
            let mut c = app.db()?;
            if locked(&c)? {
                return Err(user("error.base_used"));
            }
            let tx = c.transaction()?;
            set_base(&tx, &cur)?;
            db::put_setting(&tx, "base_by", &json!("hand"))?;
            tx.commit()?;
            drop(c);
            // The new currency is set even when its rates cannot be read now.
            let read = jobs::run(app, "base.fx");
            Ok(json!({ "error": read.err().map(|e| e.1).unwrap_or_default() }))
        }
        "fx_read" => jobs::run(app, "base.fx"),
        "fx_use" => {
            let c = app.db()?;
            let mut used = db::setting(&c, "fx.use")?;
            if !used.is_object() {
                used = json!({});
            }
            used[must(args, "currency")?] = json!(yes(args, "on"));
            db::put_setting(&c, "fx.use", &used)?;
            Ok(Value::Null)
        }
        "price_set" => {
            let c = app.db()?;
            let base = app.base(&c)?;
            db::put_setting(&c, "price", &Pricing::read(&json!({ "times": num(args, "times"), "floor": num(args, "floor"), "unit": num(args, "unit") }), &base).json())?;
            drop(c);
            jobs::costs_changed(app)?;
            Ok(Value::Null)
        }
        "keep_set" => {
            db::put_setting(&app.db()?, "keep", &json!({ "years": int(args, "years").clamp(1, 10) }))?;
            Ok(Value::Null)
        }
        "job_on" => {
            let id = must(args, "id")?;
            if !JOBS.iter().any(|j| j.0 == id) {
                return Err(user("error.gone"));
            }
            app.db()?.execute("INSERT INTO jobs (id, is_on) VALUES (?1, ?2) ON CONFLICT (id) DO UPDATE SET is_on = excluded.is_on", (id, yes(args, "on")))?;
            Ok(Value::Null)
        }
        "job_run" => {
            let list = ids(args);
            app.clone().within(move |app| {
                let mut error = String::new();
                for id in &list {
                    if let Err(e) = jobs::run(app, id) {
                        error = e.1;
                    }
                }
                Ok(json!({ "n": list.len(), "error": error }))
            })
        }
        "channel_save" | "channel_check" => {
            let (args, keep) = (args.clone(), method == "channel_save");
            app.clone().within(move |app| channel_save(app, &args, keep))
        }
        "channel_remove" => channel_remove(app, &must(args, "id")?),
        "channel_on" => {
            app.db()?.execute("UPDATE channels SET is_on = ?2 WHERE id = ?1", (must(args, "id")?, yes(args, "on")))?;
            Ok(Value::Null)
        }
        "fav_set" => {
            db::put_setting(&app.db()?, "fav", &json!(ids(args)))?;
            Ok(Value::Null)
        }
        _ => export(app, args),
    }
}
