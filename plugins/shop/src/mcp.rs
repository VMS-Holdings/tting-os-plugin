//! Standalone stdio MCP server over the plugin's SQLite file. It runs without the app: no model, no keys. Contacts are masked,
//! and nothing here sells, buys, ships or answers; a person's button does.
use crate::app::App;
use crate::rpc::{Rpc, int, must, opt, s};
use crate::util::today;
use crate::{buyers, collect, inquiries, pool, sell};
use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn content(summary: String, data: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": summary }, { "type": "text", "text": data.to_string() }] })
}

fn fail(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

fn tools() -> Value {
    let page = json!({ "type": "integer", "minimum": 1, "maximum": 200, "description": "How many rows. Default 50." });
    let text = |d: &str| json!({ "type": "string", "description": d });
    let one = |of: &[&str], d: &str| json!({ "type": "string", "enum": of, "description": d });
    let read = |name: &str, d: &str, props: Value| json!({ "name": name, "description": d, "inputSchema": { "type": "object", "properties": props, "additionalProperties": false }, "annotations": { "readOnlyHint": true } });
    let write = |name: &str, d: &str, props: Value, need: &[&str]| json!({ "name": name, "description": d, "inputSchema": { "type": "object", "properties": props, "required": need, "additionalProperties": false }, "annotations": { "readOnlyHint": false, "destructiveHint": false } });
    json!([
        read("shop_finds", "Collected products that are waiting to be put in the product pool.", json!({
            "search": text("Words in the name or the supplier's number."), "state": one(&["new", "kept", "dropped"], "Default new."), "limit": page })),
        write("shop_find_add", "Adds a product you found to the collected products. A person looks at it and puts it in the pool.", json!({
            "name": text("Name as the supplier writes it."), "supplier": text("Name or number of a registered supplier."), "price": { "type": "number", "exclusiveMinimum": 0, "description": "Buying price of one piece." },
            "currency": text("ISO 4217. Default: the supplier's currency."), "url": text("Address of the product page."), "no": text("The supplier's product number. Default: the address."),
            "min_quantity": { "type": "integer", "minimum": 1 }, "stock": { "type": "integer", "minimum": 0 }, "options": { "type": "array", "items": { "type": "string" }, "maxItems": 100 },
            "images": { "type": "array", "items": { "type": "string" }, "maxItems": 20 } }), &["name", "supplier", "price"]),
        read("shop_products", "Products in the pool with suppliers, cost in the base currency, options and stock.", json!({
            "search": text("Words in the name, the product number or the SKU."), "stock": one(&["ok", "low", "out"], "Only products with an option in this state."), "limit": page })),
        write("shop_product_update", "Changes the name, description or category of a product in the pool. Prices, suppliers and shops do not change.", json!({
            "id": text("Product number such as P000117."), "name": text("Name buyers see."), "description": text("Plain text. A blank line starts a paragraph."), "category": text("Category."), "brand": text("Brand."), "origin": text("Country of origin.") }), &["id"]),
        read("shop_listings", "Products on sale in each shop: price, profit per piece, what was sold in the last 14 days and why a sale stopped.", json!({
            "search": text("Words in the product name or number."), "state": one(&["wait", "on", "halt", "off", "check"], "wait: not uploaded yet, on: on sale, halt: paused, off: ended, check: the shop did not take it. `why` gives the reason: out is sold out, end discontinued, hand paused by a person, gone deleted in the shop."), "limit": page })),
        read("shop_orders", "Order lines with the step they are in, the shipping way and the profit. Names are masked and addresses show the city only.", json!({
            "search": text("Order number, product name, buyer number or tracking number."), "step": one(&["link", "buy", "bought", "ship", "moving", "done", "cancel"], "link: no product joined yet, buy: to order from the supplier, bought: waiting for an invoice number, ship: ready to send, moving: on the way."),
            "from": text("First day, YYYY-MM-DD. Default: 30 days ago."), "to": text("Last day, YYYY-MM-DD. Default: today."), "limit": page })),
        read("shop_buyers", "Buyers with how often and how much they bought. Contacts are masked.", json!({
            "search": text("Buyer number, or the last four digits of a phone number."), "group": one(&["first", "again", "away"], "first: one order, again: more than one, away: none for 60 days."), "limit": page })),
        read("shop_inquiries", "Inquiries with the conversation, the order they are about and the draft answer. Names are masked.", json!({
            "state": one(&["new", "sent", "done"], "Default new."), "kind": one(&inquiries::KINDS, "What it is about."), "id": text("One inquiry."), "limit": page })),
        write("shop_inquiry_draft", "Writes the draft answer of an inquiry. It is not sent: a person reads it and sends it.", json!({
            "id": text("The inquiry's id."), "text": text("The answer, in the buyer's language.") }), &["id", "text"]),
    ])
}

fn has(v: &Value, words: &str, keys: &[&str]) -> bool {
    let hay = keys.iter().map(|k| v[*k].as_str().unwrap_or_default().to_lowercase()).collect::<Vec<_>>().join(" ");
    words.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

fn cut(rows: Vec<Value>, args: &Value, what: &str) -> Value {
    let limit = Some(int(args, "limit")).filter(|n| *n > 0).unwrap_or(50).min(200) as usize;
    let all = rows.len();
    let some: Vec<Value> = rows.into_iter().take(limit).collect();
    content(format!("{} of {all} {what}.", some.len()), json!(some))
}

struct Server(Arc<App>);

impl Server {
    fn read(&self, name: &str, args: &Value) -> Rpc {
        let app = &self.0;
        let c = app.db()?;
        let goods = pool::Pool::load(&c, app.fx(&c)?)?;
        let q = s(args, "search");
        let named = |id: &Value| id.as_str().and_then(|id| goods.get(id)).map(|p| (p.no.clone(), p.name.clone())).unwrap_or_default();
        Ok(match name {
            "shop_finds" => {
                let state = opt(args, "state").unwrap_or_else(|| "new".into());
                let rows = collect::find_rows(&c, &goods)?.into_iter().filter(|r| r["state"] == json!(state) && has(r, &q, &["name", "no"])).collect();
                cut(rows, args, "collected products")
            }
            "shop_products" => {
                let state = opt(args, "stock");
                let rows = pool::rows(&c, &goods)?
                    .into_iter()
                    .filter(|r| {
                        let skus = r["skus"].as_array().cloned().unwrap_or_default();
                        let codes = json!({ "x": skus.iter().map(|k| s(k, "code")).collect::<Vec<_>>().join(" "), "name": r["name"], "raw": r["raw"], "no": r["no"] });
                        has(&codes, &q, &["x", "name", "raw", "no"]) && state.as_deref().is_none_or(|t| skus.iter().any(|k| k["state"] == t || (t == "out" && k["state"] == "end")))
                    })
                    .map(|mut r| {
                        if let Some(o) = r.as_object_mut() {
                            o.remove("images");
                        }
                        r
                    })
                    .collect();
                cut(rows, args, "products")
            }
            "shop_listings" => {
                let state = opt(args, "state");
                let rows = sell::listing_rows(&c, &goods, &app.pricing(&c)?)?
                    .into_iter()
                    .map(|mut r| {
                        let (no, name) = named(&r["product_id"]);
                        (r["product_no"], r["product"]) = (json!(no), json!(name));
                        r
                    })
                    .filter(|r| has(r, &q, &["product", "product_no"]) && state.as_ref().is_none_or(|t| r["state"] == json!(t)))
                    .collect();
                cut(rows, args, "listings")
            }
            "shop_orders" => {
                let step = opt(args, "step");
                let from = opt(args, "from").unwrap_or_else(|| (chrono::Local::now() - chrono::Duration::days(30)).format("%Y-%m-%d").to_string());
                let to = opt(args, "to").unwrap_or_else(today);
                let rows = sell::order_rows(&c, &goods, &from, &to, None)?
                    .into_iter()
                    .filter(|r| has(r, &q, &["no", "name", "given", "buyer_no", "track"]) && step.as_ref().is_none_or(|t| r["state"] == json!(t)))
                    .collect();
                cut(rows, args, "order lines")
            }
            "shop_buyers" => {
                let group = opt(args, "group");
                let rows = buyers::list(&c)?.into_iter().filter(|r| has(r, &q, &["no", "tail"]) && group.as_ref().is_none_or(|g| r["group"] == json!(g))).collect();
                cut(rows, args, "buyers")
            }
            _ => {
                let (id, kind) = (opt(args, "id"), opt(args, "kind"));
                let state = opt(args, "state").or_else(|| id.is_none().then(|| "new".to_string()));
                let rows = inquiries::rows(&c, 1000, true)?
                    .into_iter()
                    .filter(|r| id.as_ref().is_none_or(|i| r["id"] == json!(i)) && kind.as_ref().is_none_or(|k| r["kind"] == json!(k)) && state.as_ref().is_none_or(|t| r["state"] == json!(t)))
                    .collect();
                cut(rows, args, "inquiries")
            }
        })
    }

    fn call(&self, name: &str, args: &Value) -> Value {
        let app = &self.0;
        let done = match name {
            "shop_finds" | "shop_products" | "shop_listings" | "shop_orders" | "shop_buyers" | "shop_inquiries" => self.read(name, args),
            "shop_find_add" => collect::find_add(app, args).map(|v| content("Added to the collected products.".into(), v)),
            "shop_product_update" => pool::describe(app, args).map(|v| content("Saved.".into(), v)),
            "shop_inquiry_draft" => (|| {
                inquiries::set_draft(&app.db()?, &must(args, "id")?, &must(args, "text")?)?;
                Ok(content("The draft is written. It is not sent.".into(), json!({ "id": args["id"] })))
            })(),
            _ => return fail(&format!("unknown tool: {name}")),
        };
        done.unwrap_or_else(|e| {
            let (key, detail) = e.1.split_once('|').unwrap_or((&e.1, ""));
            fail(&app.t(key, &[("detail", detail.to_string())]))
        })
    }

    fn handle(&self, msg: &Value) -> Option<Value> {
        let method = msg["method"].as_str()?;
        let id = msg.get("id")?.clone();
        let result = match method {
            "initialize" => {
                let asked = msg["params"]["protocolVersion"].as_str().filter(|v| PROTOCOLS.contains(v));
                let version = env::var("TTING_TASK_MANAGER_PLUGIN_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
                json!({ "protocolVersion": asked.unwrap_or(PROTOCOLS[0]), "capabilities": { "tools": { "listChanged": false } }, "serverInfo": { "name": "shop", "version": version } })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => self.call(msg["params"]["name"].as_str().unwrap_or_default(), &msg["params"]["arguments"]),
            _ => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {method}") } })),
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }
}

pub fn run() {
    let data = PathBuf::from(env::var("TTING_TASK_MANAGER_PLUGIN_DATA").unwrap_or_default());
    let server = Server(App::alone(data, &crate::plugin_dir()));
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let reply = match &msg {
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.iter().filter_map(|m| server.handle(m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            single => server.handle(single),
        };
        if let Some(reply) = reply {
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{Mock, Resp};

    #[test]
    fn every_tool_answers_and_none_sends() {
        let server = Server(App::test(Box::new(Mock::new(|_| Resp { status: 0, ..Default::default() }))));
        let list = server.handle(&json!({ "id": 1, "method": "tools/list" })).unwrap();
        let names: Vec<String> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names.len(), 9);
        for name in &names {
            assert!(!server.call(name, &json!({})).to_string().contains("unknown tool"), "{name}");
        }
        assert_eq!(server.call("shop_send", &json!({}))["isError"], true);
    }
}
