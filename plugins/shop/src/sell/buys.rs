//! Buying from suppliers: for an order that the supplier ships, or for our warehouse.
use super::ships::put_track;
use crate::app::App;
use crate::calc;
use crate::db;
use crate::pool::{Offer, Pool};
use crate::rpc::{Out, Rpc, ids, int, must, num, s, user};
use crate::sheet::{self, Cell};
use crate::util::{local, new_id, now, today};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::Arc;

struct Buy {
    id: String,
    no: String,
    line: Option<String>,
    product: String,
    sku: String,
    supplier: Option<String>,
    offer_no: String,
    qty: i64,
    price: Option<f64>,
    local: Option<f64>,
    intl: Option<f64>,
    cur: Option<String>,
    rate: Option<f64>,
    state: String,
    at: Option<String>,
    created: String,
}

const BUY: &str = "SELECT id, no, line_id, product_id, sku_id, supplier_id, offer_no, qty, price, local_fee, intl_fee, currency, rate, state, at, created_at FROM purchase_lines";

fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Buy> {
    Ok(Buy {
        id: r.get(0)?,
        no: r.get(1)?,
        line: r.get(2)?,
        product: r.get(3)?,
        sku: r.get(4)?,
        supplier: r.get(5)?,
        offer_no: r.get(6)?,
        qty: r.get(7)?,
        price: r.get(8)?,
        local: r.get(9)?,
        intl: r.get(10)?,
        cur: r.get(11)?,
        rate: r.get(12)?,
        state: r.get(13)?,
        at: r.get(14)?,
        created: r.get(15)?,
    })
}

/// What a purchase costs: as it was ordered, or as it would be ordered now.
struct Terms {
    supplier: String,
    no: String,
    cur: String,
    price: f64,
    local: f64,
    intl: f64,
    rate: Option<f64>,
}

impl Terms {
    fn of(pool: &Pool, b: &Buy) -> Option<Self> {
        if let (Some(supplier), Some(price), Some(cur)) = (&b.supplier, b.price, &b.cur) {
            return Some(Terms {
                supplier: supplier.clone(),
                no: b.offer_no.clone(),
                cur: cur.clone(),
                price,
                local: b.local.unwrap_or(0.0),
                intl: b.intl.unwrap_or(0.0),
                rate: b.rate,
            });
        }
        let o: &Offer = pool.offer(pool.get(&b.product)?)?;
        let v = pool.suppliers.get(&o.supplier_id)?;
        let extra = o.skus.get(&b.sku).map_or(0.0, |x| x.0);
        Some(Terms { supplier: v.id.clone(), no: o.no.clone(), cur: v.cur.clone(), price: o.price + extra, local: o.local, intl: o.intl, rate: pool.fx.rate(&v.cur) })
    }

    fn foreign(&self, qty: i64) -> f64 {
        (self.price + self.local) * qty as f64
    }

    fn base(&self, qty: i64, rate: f64) -> f64 {
        calc::unit_cost(self.price, 0.0, self.local, self.intl, rate) * qty as f64
    }
}

/// A purchase to be ordered: for an order line, or `(sku, qty)` for the warehouse.
pub fn add(c: &Connection, line: Option<&str>, stock: Option<(&str, i64)>) -> Out<()> {
    let day = today().replace('-', "");
    let no = db::next_no(c, &format!("B{}-", &day[2..]), 2)?;
    match (line, stock) {
        (Some(line), _) => c.execute(
            "INSERT INTO purchase_lines (id, no, line_id, product_id, sku_id, qty, state, created_at)
             SELECT ?1, ?2, id, product_id, sku_id, qty, 'buy', ?3 FROM order_lines WHERE id = ?4",
            (new_id(), no, now(), line),
        )?,
        (None, Some((sku, qty))) => c.execute(
            "INSERT INTO purchase_lines (id, no, product_id, sku_id, qty, state, created_at) SELECT ?1, ?2, product_id, id, ?3, 'buy', ?4 FROM skus WHERE id = ?5",
            (new_id(), no, qty, now(), sku),
        )?,
        _ => 0,
    };
    Ok(())
}

fn rows(c: &Connection, pool: &Pool) -> rusqlite::Result<Vec<Value>> {
    let list = db::all(c, &format!("{BUY} WHERE state <> 'in' OR created_at >= ?1 ORDER BY no DESC"), [crate::util::ago(chrono::Duration::days(365))], read)?;
    list.into_iter()
        .map(|b| {
            let t = Terms::of(pool, &b);
            let name: Option<(String, String)> = db::one(
                c,
                "SELECT p.name, k.name FROM skus k JOIN products p ON p.id = k.product_id WHERE k.id = ?1",
                [&b.sku],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let (name, option) = name.unwrap_or_default();
            let order: Option<(String, String)> = match &b.line {
                Some(l) => db::one(c, "SELECT o.no, o.channel_id FROM order_lines l JOIN orders o ON o.id = l.order_id WHERE l.id = ?1", [l], |r| Ok((r.get(0)?, r.get(1)?)))?,
                None => None,
            };
            let base = t.as_ref().and_then(|t| t.rate.map(|r| t.base(b.qty, r)));
            Ok(json!({
                "id": b.id, "no": b.no, "line_id": b.line, "order_no": order.as_ref().map(|o| &o.0), "channel_id": order.as_ref().map(|o| &o.1),
                "product_id": b.product, "sku_id": b.sku, "name": name, "option": option, "qty": b.qty, "state": b.state,
                "at": b.at.as_deref().map(local), "day": local(b.at.as_deref().unwrap_or(&b.created)),
                "supplier_id": t.as_ref().map(|t| &t.supplier), "offer_no": t.as_ref().map(|t| &t.no), "cur": t.as_ref().map(|t| &t.cur),
                "price": t.as_ref().map(|t| t.price), "local": t.as_ref().map(|t| t.local), "intl": t.as_ref().map(|t| t.intl),
                "rate": t.as_ref().and_then(|t| t.rate), "foreign": t.as_ref().map(|t| t.foreign(b.qty)), "base": base,
            }))
        })
        .collect()
}

fn chosen(c: &Connection, list: &[String], state: &str) -> Out<Vec<Buy>> {
    let mut out = vec![];
    for id in list {
        if let Some(b) = db::one(c, &format!("{BUY} WHERE id = ?1 AND state = ?2"), (id, state), read)? {
            out.push(b);
        }
    }
    Ok(out)
}

/// The order for one supplier, as a sheet or as text to paste. Lines the supplier ships carry the receiver.
fn buy_sheet(app: &App, args: &Value) -> Rpc {
    let c = app.db()?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let supplier = must(args, "supplier_id")?;
    let v = pool.suppliers.get(&supplier).ok_or_else(|| user("error.no_supplier"))?;
    let mut rows = vec![];
    for b in chosen(&c, &ids(args), "buy")? {
        let Some(t) = Terms::of(&pool, &b).filter(|t| t.supplier == supplier) else { continue };
        let (name, raw, option): (String, String, String) = db::one(
            &c,
            "SELECT p.name, p.raw_name, k.name FROM skus k JOIN products p ON p.id = k.product_id WHERE k.id = ?1",
            [&b.sku],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?
        .unwrap_or_default();
        let to: [String; 5] = match &b.line {
            Some(l) => db::one(
                &c,
                "SELECT o.to_name, o.to_tel, o.zip, o.address, o.memo FROM order_lines l JOIN orders o ON o.id = l.order_id WHERE l.id = ?1",
                [l],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?]),
            )?
            .unwrap_or_default(),
            None => Default::default(),
        };
        let text = |s: &str| Cell::Text(s.to_string());
        let mut row = vec![text(&b.no), text(&t.no), text(if raw.is_empty() { &name } else { &raw }), text(&option), Cell::Number(b.qty as f64), Cell::Number(t.price)];
        row.extend(to.iter().map(|x| text(x)));
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(user("error.nothing_to_save"));
    }
    let direct = rows.iter().any(|r| r[6..].iter().any(|x| matches!(x, Cell::Text(t) if !t.is_empty())));
    let keys = ["no", "offer_no", "name", "option", "qty", "price", "to_name", "to_tel", "zip", "address", "memo"];
    let width = if direct { keys.len() } else { 6 };
    rows.iter_mut().for_each(|r| r.truncate(width));
    let mut head: Vec<String> = keys[..width].iter().map(|k| app.t(&format!("sheet.buy.{k}"), &[])).collect();
    if s(args, "as") == "text" {
        let cell = |x: &Cell| match x {
            Cell::Text(t) => t.replace(['\t', '\n'], " "),
            Cell::Number(n) => n.to_string(),
        };
        let lines: Vec<String> = std::iter::once(head.join("\t")).chain(rows.iter().map(|r| r.iter().map(cell).collect::<Vec<_>>().join("\t"))).collect();
        return Ok(json!({ "text": lines.join("\n") }));
    }
    if direct {
        // For the supplier to fill in and send back.
        head.extend(["sheet.col.courier", "sheet.col.track"].map(|k| app.t(k, &[])));
        rows.iter_mut().for_each(|r| r.extend([Cell::Text(String::new()), Cell::Text(String::new())]));
    }
    let title = app.t("sheet.buy.file", &[]);
    let (path, file) = app.out_file(&format!("{title}_{}_{}.xlsx", v.name, today().replace('-', "")))?;
    sheet::write(&path, &title, &head, &rows).map_err(user)?;
    Ok(json!({ "file": file, "n": rows.len() }))
}

/// `groups`: `{supplier_id, rate, ids}`. The prices and the rate of this moment stay with the purchase.
fn buy_done(app: &App, args: &Value) -> Rpc {
    let mut c = app.db()?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let tx = c.transaction()?;
    let at = now();
    let mut n = 0;
    for g in args["groups"].as_array().into_iter().flatten() {
        let supplier = must(g, "supplier_id")?;
        let v = pool.suppliers.get(&supplier).ok_or_else(|| user("error.no_supplier"))?;
        let rate = match num(g, "rate") {
            r if r > 0.0 => r,
            _ => pool.fx.rate(&v.cur).ok_or_else(|| user("error.no_rate"))?,
        };
        let list: Vec<(Buy, Terms)> = chosen(&tx, &ids(g), "buy")?
            .into_iter()
            .filter_map(|b| Terms::of(&pool, &b).filter(|t| t.supplier == supplier).map(|t| (b, t)))
            .collect();
        if list.is_empty() {
            continue;
        }
        let order = new_id();
        let day = today().replace('-', "");
        let foreign: f64 = list.iter().map(|(b, t)| t.foreign(b.qty)).sum();
        let base: f64 = list.iter().map(|(b, t)| t.base(b.qty, rate)).sum();
        tx.execute(
            "INSERT INTO purchase_orders (id, no, supplier_id, currency, foreign_total, rate, base_total, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            (&order, db::next_no(&tx, &format!("O{}-", &day[2..]), 2)?, &supplier, &v.cur, foreign, rate, base, &at),
        )?;
        for (b, t) in &list {
            tx.execute(
                "UPDATE purchase_lines SET purchase_id = ?2, supplier_id = ?3, offer_no = ?4, price = ?5, local_fee = ?6, intl_fee = ?7, currency = ?8, rate = ?9, state = 'bought', at = ?10 WHERE id = ?1",
                rusqlite::params![b.id, order, supplier, t.no, t.price, t.local, t.intl, t.cur, rate, at],
            )?;
            if let Some(line) = &b.line {
                tx.execute("UPDATE order_lines SET state = 'bought', cost = ?2 WHERE id = ?1 AND state = 'buy'", (line, t.base(b.qty, rate)))?;
            }
            n += 1;
        }
    }
    tx.commit()?;
    Ok(json!({ "n": n }))
}

pub fn call(app: &Arc<App>, method: &str, args: &Value) -> Rpc {
    match method {
        "buys" => {
            let c = app.db()?;
            let pool = Pool::load(&c, app.fx(&c)?)?;
            Ok(json!(rows(&c, &pool)?))
        }
        "buy_add" => {
            let mut c = app.db()?;
            let tx = c.transaction()?;
            let mut n = 0;
            for i in args["items"].as_array().into_iter().flatten() {
                let qty = int(i, "qty");
                if qty > 0 {
                    add(&tx, None, Some((&must(i, "sku_id")?, qty)))?;
                    n += 1;
                }
            }
            tx.commit()?;
            Ok(json!({ "n": n }))
        }
        "buy_sheet" => buy_sheet(app, args),
        "buy_done" => buy_done(app, args),
        "track" => {
            let c = app.db()?;
            let line: String = db::one(&c, "SELECT line_id FROM purchase_lines WHERE id = ?1 AND state = 'bought'", [must(args, "id")?], |r| r.get::<_, Option<String>>(0))?
                .flatten()
                .ok_or_else(|| user("error.gone"))?;
            put_track(&c, &line, &s(args, "carrier"), &must(args, "track")?)?;
            Ok(Value::Null)
        }
        "stock_in" => {
            let mut c = app.db()?;
            let tx = c.transaction()?;
            let mut n = 0;
            for b in chosen(&tx, &ids(args), "bought")? {
                if b.line.is_none() {
                    tx.execute("UPDATE skus SET stock = stock + ?2 WHERE id = ?1", (&b.sku, b.qty))?;
                    tx.execute("UPDATE purchase_lines SET state = 'in', in_at = ?2 WHERE id = ?1", (&b.id, now()))?;
                    n += b.qty;
                }
            }
            tx.commit()?;
            Ok(json!({ "n": n }))
        }
        _ => {
            let c = app.db()?;
            for id in ids(args) {
                c.execute("DELETE FROM purchase_lines WHERE id = ?1 AND state = 'buy' AND line_id IS NULL", [&id])?;
            }
            Ok(Value::Null)
        }
    }
}
