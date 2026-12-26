//! Selling: products in shops, orders, buying from suppliers, and shipping.
mod buys;
mod listings;
mod orders;
mod ships;

use crate::app::App;
use crate::db;
use crate::link::shopify::{self, Shop};
use crate::net::Fail;
use crate::rpc::{Out, Rpc, lock, user};
use rusqlite::{Connection, Row};
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use listings::{halt_sold_out, prices, rows as listing_rows, settle, settle_later, uploaded_count};
pub use orders::{collect_all, decide_all, order_rows};
pub use ships::{rule_rows, seed, way_rows};

pub const METHODS: &[&str] = &[
    "listings", "list_add", "list_send", "price_set", "price_calc", "price_send", "halt", "resume", "uploaded", "recheck",
    "goods_file", "orders", "collect", "orders_file", "link", "way_set", "product_way", "cancel", "done", "buys", "buy_add",
    "buy_sheet", "buy_done", "track", "stock_in", "buy_drop", "track_set", "send", "sent_file", "invoice_file", "courier_file",
    "way_save", "way_remove", "rule_save", "rule_move", "rule_remove", "rule_on", "rules_apply",
];

#[derive(Debug, Clone)]
pub struct Channel {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub cur: String,
    pub fee: f64,
    pub on: bool,
    pub config: Value,
}

impl Channel {
    pub fn api(&self) -> bool {
        self.kind == "shopify"
    }
}

fn read(r: &Row<'_>) -> rusqlite::Result<Channel> {
    Ok(Channel {
        id: r.get(0)?,
        kind: r.get(1)?,
        name: r.get(2)?,
        cur: r.get(3)?,
        fee: r.get(4)?,
        on: r.get(5)?,
        config: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or(Value::Null),
    })
}

const CHANNEL: &str = "SELECT id, kind, name, currency, fee, is_on, config FROM channels";

/// Every shop, removed ones too: old orders still name them.
pub fn channels(c: &Connection) -> rusqlite::Result<Vec<Channel>> {
    db::all(c, &format!("{CHANNEL} ORDER BY pos"), [], read)
}

pub fn channel(c: &Connection, id: &str) -> Out<Channel> {
    db::one(c, &format!("{CHANNEL} WHERE id = ?1"), [id], read)?.ok_or_else(|| user("error.no_channel"))
}

/// Calls the shop with its token, making a new one when it ended.
pub fn with_shop<T>(app: &App, ch: &Channel, f: impl Fn(&Shop<'_>) -> Result<T, Fail>) -> Result<T, Fail> {
    let store = ch.config["store"].as_str().unwrap_or_default().to_string();
    let kept = lock(&app.tokens).get(&ch.id).filter(|t| t.1 > Instant::now()).map(|t| t.0.clone());
    if let Some(token) = kept {
        match f(&Shop { http: &*app.http, store: store.clone(), token }) {
            Err(Fail::Auth) => {
                lock(&app.tokens).remove(&ch.id);
            }
            r => return r,
        }
    }
    let secret = app.host.secret(&format!("channel.{}.client_secret", ch.id)).ok_or(Fail::Auth)?;
    let id = ch.config["client_id"].as_str().unwrap_or_default();
    let t = shopify::token(&*app.http, &store, id, &secret)?;
    let until = Instant::now() + Duration::from_secs(t.lasts.saturating_sub(120));
    lock(&app.tokens).insert(ch.id.clone(), (t.access.clone(), until));
    f(&Shop { http: &*app.http, store, token: t.access })
}

pub fn call(app: &Arc<App>, method: &str, args: &Value) -> Rpc {
    match method {
        "listings" | "list_add" | "list_send" | "price_set" | "price_calc" | "price_send" | "halt" | "resume" | "uploaded" | "recheck" | "goods_file" => {
            listings::call(app, method, args)
        }
        "orders" | "collect" | "orders_file" | "link" | "way_set" | "product_way" | "cancel" | "done" => orders::call(app, method, args),
        "buys" | "buy_add" | "buy_sheet" | "buy_done" | "track" | "stock_in" | "buy_drop" => buys::call(app, method, args),
        _ => ships::call(app, method, args),
    }
}
