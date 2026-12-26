//! Collecting: where products are found, what was found, and putting them in the pool.
use crate::app::App;
use crate::calc;
use crate::db;
use crate::link::{Found, FoundOption, domeggook, page};
use crate::net::Fail;
use crate::pool::{self, NewOffer, NewProduct, NewSku, Pool, pair_rate};
use crate::rpc::{Out, Rpc, ids, int, list, must, num, opt, s, said, user};
use crate::sheet::{self, Cell};
use crate::util::{clip, local, new_id, now, number};
use crate::{jobs, sell};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::Arc;

pub const METHODS: &[&str] = &[
    "finds", "find_keep", "find_state", "find_image", "source_save", "source_remove", "source_on", "source_run",
    "source_file", "read_url", "bulk_template", "bulk_read", "bulk_add",
];

const PAGES: u32 = 5;

/// What is new and what changed in one read of a source.
#[derive(Default)]
pub struct Got {
    pub new: usize,
    pub same: usize,
    pub ask: usize,
    pub error: String,
}

fn norm(s: &str) -> Vec<char> {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// How alike two names are, 0 to 1, by the pairs of letters they share.
fn alike(a: &str, b: &str) -> f64 {
    let pairs = |s: &str| -> Vec<(char, char)> { norm(s).windows(2).map(|w| (w[0], w[1])).collect() };
    let (a, mut b) = (pairs(a), pairs(b));
    let total = a.len() + b.len();
    if total == 0 {
        return 0.0;
    }
    let mut same = 0;
    for p in a {
        if let Some(n) = b.iter().position(|x| *x == p) {
            b.swap_remove(n);
            same += 1;
        }
    }
    2.0 * same as f64 / total as f64
}

/// The product in the pool a found one is the same as, by name.
fn same_as(pool: &Pool, name: &str) -> Option<String> {
    pool.products
        .iter()
        .map(|p| (alike(name, &p.raw).max(alike(name, &p.name)), &p.id))
        .filter(|(n, _)| *n >= 0.72)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id)| id.clone())
}

fn put_found(c: &Connection, pool: &Pool, source: Option<&str>, supplier: &str, f: &Found, got: &mut Got) -> Out<()> {
    let v = pool.suppliers.get(supplier).ok_or_else(|| user("error.no_supplier"))?;
    let rate = pair_rate(&pool.fx, &f.currency, &v.cur).ok_or_else(|| user("error.no_rate"))?;
    let no = if f.no.is_empty() { &f.url } else { &f.no };
    if f.name.trim().is_empty() || no.is_empty() {
        return Ok(());
    }
    let in_pool: Option<String> = db::one(
        c,
        "SELECT o.product_id FROM offers o JOIN products p ON p.id = o.product_id WHERE o.supplier_id = ?1 AND o.no = ?2 AND p.gone = 0",
        (supplier, no),
        |r| r.get(0),
    )?;
    let options: Vec<Value> = f
        .options
        .iter()
        .map(|o| json!({ "key": o.key, "name": o.name, "extra": o.extra * rate, "stock": o.stock }))
        .collect();
    let img = if jobs::is_on(c, "collect.image")? {
        match f.image_ok {
            Some(true) => "ok",
            Some(false) => "no",
            None => "ask",
        }
    } else {
        "ask"
    };
    let known = db::count(c, "SELECT count(*) FROM finds WHERE supplier_id = ?1 AND no = ?2", (supplier, no))? > 0;
    let same = if in_pool.is_none() && jobs::is_on(c, "collect.same")? { same_as(pool, &f.name) } else { None };
    if !known && f.ended {
        return Ok(());
    }
    if !known && in_pool.is_none() {
        got.new += 1;
        got.same += usize::from(same.is_some());
        got.ask += usize::from(img == "ask");
    }
    c.execute(
        "INSERT INTO finds (id, source_id, supplier_id, no, name, url, price, local_fee, intl_fee, moq, stock, options, images, img, state, same_id, product_id, at, seen_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?18)
         ON CONFLICT (supplier_id, no) DO UPDATE SET name = excluded.name, url = excluded.url, price = excluded.price, moq = excluded.moq, stock = excluded.stock,
           options = excluded.options, images = excluded.images, local_fee = excluded.local_fee, seen_at = excluded.seen_at,
           img = CASE WHEN finds.img = 'ask' THEN excluded.img ELSE finds.img END",
        rusqlite::params![
            new_id(), source, supplier, no, clip(&f.name, 300), f.url, f.price * rate,
            f.local_fee.map(|x| x * rate).unwrap_or(v.local), v.intl, f.moq.max(1),
            if f.sold_out { Some(0) } else { f.stock }, json!(options).to_string(), json!(f.images).to_string(), img,
            if in_pool.is_some() { "kept" } else { "new" }, same, in_pool, now()
        ],
    )?;
    Ok(())
}

struct Source {
    id: String,
    kind: String,
    supplier: Option<String>,
    config: Value,
}

fn source(c: &Connection, id: &str) -> Out<Source> {
    db::one(c, "SELECT id, kind, supplier_id, config FROM sources WHERE id = ?1", [id], |r| {
        Ok(Source {
            id: r.get(0)?,
            kind: r.get(1)?,
            supplier: r.get(2)?,
            config: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or(Value::Null),
        })
    })?
    .ok_or_else(|| user("error.gone"))
}

/// Reads one source now. What was read before a failure is kept.
pub fn run(app: &App, id: &str) -> Out<Got> {
    let Some(_hold) = app.hold(&format!("source.{id}")) else {
        return Err(user("error.busy"));
    };
    let c = app.db()?;
    let src = source(&c, id)?;
    drop(c);
    let supplier = src.supplier.clone().ok_or_else(|| user("error.no_supplier"))?;
    let mut got = Got::default();
    match src.kind.as_str() {
        "domeggook" => {
            let key = pool::supplier_key(app, &supplier).ok_or(Fail::Auth);
            let q = domeggook::Query {
                words: s(&src.config, "words"),
                price_from: src.config["price_from"].as_f64(),
                price_to: src.config["price_to"].as_f64(),
                stock_from: src.config["stock_from"].as_i64(),
            };
            let mut page = 1;
            loop {
                let read = key.clone().and_then(|k| domeggook::search(&*app.http, &k, &q, page));
                match read {
                    Ok((found, more)) => {
                        let before = got.new;
                        let c = app.db()?;
                        let pool = Pool::load(&c, app.fx(&c)?)?;
                        let mut fresh = vec![];
                        for f in found {
                            let known = db::count(&c, "SELECT count(*) FROM finds WHERE supplier_id = ?1 AND no = ?2", (&supplier, &f.no))? > 0;
                            if known {
                                put_found(&c, &pool, Some(&src.id), &supplier, &f, &mut got)?;
                            } else {
                                fresh.push(f);
                            }
                        }
                        drop(c);
                        // The list leaves out options, delivery and whether the images may be used.
                        for f in fresh {
                            let full = key.clone().and_then(|k| domeggook::item(&*app.http, &k, &f.no));
                            let limited = matches!(full, Err(Fail::Rate(_)) | Err(Fail::Auth));
                            let c = app.db()?;
                            put_found(&c, &pool, Some(&src.id), &supplier, full.as_ref().unwrap_or(&f), &mut got)?;
                            if limited {
                                break;
                            }
                        }
                        if !more || page >= PAGES || got.new == before {
                            break;
                        }
                        page += 1;
                    }
                    Err(f) => {
                        got.error = said(f.key(), &f.detail());
                        break;
                    }
                }
            }
        }
        "page" => {
            for url in list(&src.config, "urls") {
                match page::read(&*app.http, &url) {
                    Ok(f) => {
                        let c = app.db()?;
                        let pool = Pool::load(&c, app.fx(&c)?)?;
                        if let Err(e) = put_found(&c, &pool, Some(&src.id), &supplier, &f, &mut got) {
                            got.error = e.1;
                        }
                    }
                    Err(f) => got.error = said(f.key(), &f.detail()),
                }
            }
        }
        _ => {}
    }
    let c = app.db()?;
    c.execute(
        "UPDATE sources SET last_at = ?2, got = ?3, error = ?4 WHERE id = ?1",
        (id, now(), got.new as i64, &got.error),
    )?;
    Ok(got)
}

pub fn source_rows(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    db::all(
        c,
        "SELECT id, kind, name, supplier_id, config, every, is_on, last_at, got, error FROM sources ORDER BY created_at",
        [],
        |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?, "supplier_id": r.get::<_, Option<String>>(3)?,
                "config": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(Value::Null), "every": r.get::<_, String>(5)?,
                "on": r.get::<_, bool>(6)?, "last_at": r.get::<_, Option<String>>(7)?.as_deref().map(local), "got": r.get::<_, i64>(8)?, "error": r.get::<_, String>(9)?,
            }))
        },
    )
}

pub fn find_rows(c: &Connection, pool: &Pool) -> rusqlite::Result<Vec<Value>> {
    db::all(
        c,
        "SELECT f.id, f.source_id, f.supplier_id, f.no, f.name, f.url, f.price, f.local_fee, f.intl_fee, f.moq, f.stock, f.options, f.images, f.img,
           f.state, f.same_id, f.product_id, f.at
         FROM finds f WHERE f.state <> 'kept' OR f.at >= ?1 ORDER BY f.at DESC LIMIT 3000",
        [crate::util::ago(chrono::Duration::days(180))],
        |r| {
            let supplier: String = r.get(2)?;
            let (price, local_fee, intl): (f64, f64, f64) = (r.get(6)?, r.get(7)?, r.get(8)?);
            let cur = pool.suppliers.get(&supplier).map(|v| v.cur.clone()).unwrap_or_default();
            let images: Vec<String> = serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default();
            let options: Vec<Value> = serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default();
            let same: Option<String> = r.get(15)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?, "source_id": r.get::<_, Option<String>>(1)?, "supplier_id": supplier, "no": r.get::<_, String>(3)?,
                "name": r.get::<_, String>(4)?, "url": r.get::<_, String>(5)?, "price": price, "local": local_fee, "intl": intl, "moq": r.get::<_, i64>(9)?,
                "stock": r.get::<_, Option<i64>>(10)?, "options": options.len(), "image": images.first(), "img": r.get::<_, String>(13)?,
                "state": r.get::<_, String>(14)?, "same": same.as_deref().and_then(|id| pool.get(id)).map(|p| json!({ "id": p.id, "name": p.name })),
                "product_id": r.get::<_, Option<String>>(16)?, "at": local(&r.get::<_, String>(17)?),
                "cost": pool.fx.rate(&cur).filter(|_| price > 0.0).map(|x| calc::unit_cost(price, 0.0, local_fee, intl, x)),
            }))
        },
    )
}

/// Puts found products in the pool: a new product, or one more supplier of the product it is the same as.
fn keep(app: &Arc<App>, args: &Value) -> Rpc {
    let mut c = app.db()?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let tx = c.transaction()?;
    let alone = ids(&json!({ "ids": args["alone"] }));
    let (mut added, mut joined, mut made) = (0, 0, vec![]);
    for id in ids(args) {
        let Some((supplier, no, name, url, price, local, intl, moq, stock, options, images, img, same)) = db::one(
            &tx,
            "SELECT supplier_id, no, name, url, price, local_fee, intl_fee, moq, stock, options, images, img, same_id FROM finds WHERE id = ?1 AND state = 'new'",
            [&id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, f64>(4)?,
                    r.get::<_, f64>(5)?,
                    r.get::<_, f64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, String>(11)?,
                    r.get::<_, Option<String>>(12)?,
                ))
            },
        )?
        else {
            continue;
        };
        let offer = NewOffer { supplier_id: supplier, no, url, price, local, intl, moq, stock };
        let same = same.filter(|p| pool.get(p).is_some() && !alone.contains(&id));
        let product = match same {
            Some(p) => {
                pool::add_offer(&tx, &p, &offer)?;
                joined += 1;
                p
            }
            None => {
                let options: Vec<Value> = serde_json::from_str(&options).unwrap_or_default();
                let mut skus: Vec<NewSku> = options
                    .iter()
                    .map(|o| NewSku { code: String::new(), name: s(o, "name"), stock: 0, key: s(o, "key"), extra: num(o, "extra"), there: o["stock"].as_i64() })
                    .collect();
                if skus.is_empty() {
                    skus.push(NewSku { code: String::new(), name: String::new(), stock: 0, key: String::new(), extra: 0.0, there: None });
                }
                let new = NewProduct { name: name.clone(), raw: name, img, ..Default::default() };
                let p = pool::add_product(&tx, new, &skus, Some(&offer))?;
                let urls: Vec<String> = serde_json::from_str(&images).unwrap_or_default();
                pool::add_image_urls(&tx, &p, &urls)?;
                added += 1;
                made.push(p.clone());
                p
            }
        };
        tx.execute("UPDATE finds SET state = 'kept', product_id = ?2 WHERE id = ?1", (&id, &product))?;
    }
    tx.commit()?;
    if added > 0 {
        jobs::after(app, "pool.write", |app| {
            let n = pool::write_texts(app, None)?;
            Ok(json!({ "n": n }))
        });
    }
    if joined > 0 {
        sell::settle_later(app);
    }
    Ok(json!({ "added": added, "joined": joined, "products": made }))
}

fn source_save(app: &Arc<App>, args: &Value) -> Rpc {
    let name = must(args, "name")?;
    let kind = must(args, "kind")?;
    if !["domeggook", "page", "file"].contains(&kind.as_str()) {
        return Err(user("error.need_kind"));
    }
    let every = s(args, "every");
    let every = if kind == "file" {
        "hand"
    } else if ["hour", "06:00", "07:00", "hand"].contains(&every.as_str()) {
        &every
    } else {
        "07:00"
    };
    let cfg = &args["config"];
    let config = match kind.as_str() {
        "domeggook" => json!({ "words": s(cfg, "words"), "price_from": cfg["price_from"].as_f64(), "price_to": cfg["price_to"].as_f64(), "stock_from": cfg["stock_from"].as_i64() }),
        "page" => {
            let mut urls: Vec<String> = list(cfg, "urls").iter().map(|u| u.trim().to_string()).filter(|u| url::Url::parse(u).is_ok_and(|x| x.scheme().starts_with("http"))).collect();
            urls.dedup();
            if urls.is_empty() {
                return Err(user("error.need_url"));
            }
            json!({ "urls": urls })
        }
        _ => json!({}),
    };
    let c = app.db()?;
    let supplier = match opt(args, "supplier_id") {
        Some(id) => id,
        None if kind == "domeggook" => {
            let old: Option<String> = db::one(&c, "SELECT supplier_id FROM sources WHERE kind = 'domeggook' LIMIT 1", [], |r| r.get(0))?;
            match old {
                Some(id) => id,
                None => pool::add_supplier(&c, &app.t("supplier.domeggook", &[]), "KRW", "api", (0.0, 0.0), "direct", "sheet", "")?,
            }
        }
        None => return Err(user("error.need_supplier_id")),
    };
    if kind == "domeggook" {
        match opt(args, "key") {
            Some(key) => {
                let q = domeggook::Query { words: s(&config, "words"), ..Default::default() };
                domeggook::search(&*app.http, &key, &q, 1)?;
                app.host.set_secret(&format!("supplier.{supplier}.key"), Some(&key)).map_err(|_| user("error.secret"))?;
            }
            None if pool::supplier_key(app, &supplier).is_none() => return Err(user("error.need_key")),
            None => {}
        }
    }
    let id = opt(args, "id").unwrap_or_else(new_id);
    c.execute(
        "INSERT INTO sources (id, kind, name, supplier_id, config, every, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, supplier_id = excluded.supplier_id, config = excluded.config, every = excluded.every",
        (&id, &kind, clip(&name, 120), &supplier, config.to_string(), every, now()),
    )?;
    Ok(json!({ "id": id }))
}

/// A column of a goods file by the words shops and people use for it.
fn column(head: &[String], words: &[&str]) -> Option<usize> {
    let clean = |s: &str| -> String { norm(s).into_iter().collect() };
    let heads: Vec<String> = head.iter().map(|h| clean(h)).collect();
    words
        .iter()
        .find_map(|w| heads.iter().position(|h| *h == clean(w)))
        .or_else(|| words.iter().find_map(|w| heads.iter().position(|h| h.contains(&clean(w)))))
}

struct GoodsRow {
    supplier: String,
    found: Found,
    category: String,
    stock: i64,
}

fn goods(t: &sheet::Table) -> Out<Vec<GoodsRow>> {
    let col = |w: &[&str]| column(&t.head, w);
    let name = col(&["상품명", "제품명", "품명", "name", "product name", "title", "商品名", "商品名称", "nombre", "nom", "nome"]);
    let price = col(&["구매가", "공급가", "도매가", "단가", "판매가", "가격", "price", "cost", "仕入れ値", "価格", "进价", "价格", "precio", "prix", "preço"]);
    let (Some(name), Some(price)) = (name, price) else {
        return Err(user("error.not_goods"));
    };
    let supplier = col(&["공급처", "supplier", "仕入先", "供应商", "proveedor", "fournisseur", "fornecedor"]);
    let no = col(&["공급처 상품번호", "상품번호", "상품코드", "품번", "supplier no", "supplier product no", "product no", "sku", "code", "ref", "商品番号", "商品编号", "código", "référence"]);
    let options = col(&["옵션", "options", "option", "variant", "オプション", "选项", "规格", "opciones", "variantes", "opções"]);
    let moq = col(&["최소 수량", "최소수량", "moq", "minimum order", "minimum quantity", "最小数量", "最少数量", "cantidad mínima", "pedido mínimo", "commande minimale", "quantité minimale", "quantidade mínima"]);
    let stock = col(&["창고 재고", "stock here", "倉庫在庫", "仓库库存", "en almacén", "en entrepôt", "no depósito"]);
    let there = col(&["공급처 재고", "재고", "재고수량", "stock", "在庫", "库存", "existencias", "estoque"]).filter(|n| Some(*n) != stock);
    let image = col(&["이미지", "image", "画像", "图片", "imagen", "imagem"]);
    let url = col(&["상품 주소", "상품 페이지", "product page", "url", "link", "商品URL", "商品链接", "página del producto", "enlace", "page produit", "lien"]).filter(|n| Some(*n) != image);
    let category = col(&["카테고리", "분류", "category", "カテゴリ", "分类", "categoría", "catégorie", "categoria"]);
    let cell = |r: &[String], n: Option<usize>| n.and_then(|n| r.get(n)).map(|v| v.trim().to_string()).unwrap_or_default();
    Ok(t.rows
        .iter()
        .filter(|r| !cell(r, Some(name)).is_empty())
        .map(|r| {
            let opts = cell(r, options);
            GoodsRow {
                supplier: cell(r, supplier),
                category: cell(r, category),
                stock: number(&cell(r, stock)).unwrap_or(0.0) as i64,
                found: Found {
                    no: cell(r, no),
                    name: cell(r, Some(name)),
                    url: cell(r, url),
                    price: number(&cell(r, Some(price))).unwrap_or(0.0),
                    stock: number(&cell(r, there)).map(|v| v as i64),
                    moq: number(&cell(r, moq)).unwrap_or(1.0) as i64,
                    options: opts
                        .split(['/', ',', '\n', '|'])
                        .map(str::trim)
                        .filter(|o| !o.is_empty())
                        .map(|o| FoundOption { key: o.into(), name: o.into(), ..Default::default() })
                        .collect(),
                    images: cell(r, image).split([',', '\n', ' ']).filter(|u| u.starts_with("http")).map(String::from).collect(),
                    ..Default::default()
                },
            }
        })
        .collect())
}

/// A goods file read into a source of its supplier.
fn source_file(app: &App, args: &Value) -> Rpc {
    let table = app.table(args)?;
    let c = app.db()?;
    let src = source(&c, &must(args, "id")?)?;
    let supplier = src.supplier.ok_or_else(|| user("error.no_supplier"))?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let mut got = Got::default();
    let rows = goods(&table)?;
    let tx = c.unchecked_transaction()?;
    for r in &rows {
        let mut f = r.found.clone();
        if f.no.is_empty() {
            f.no = f.name.clone();
        }
        if f.price > 0.0 {
            put_found(&tx, &pool, Some(&src.id), &supplier, &f, &mut got)?;
        }
    }
    tx.execute("UPDATE sources SET last_at = ?2, got = ?3, error = '' WHERE id = ?1", (&src.id, now(), got.new as i64))?;
    tx.commit()?;
    Ok(json!({ "rows": rows.len(), "new": got.new }))
}

/// One product an assistant found.
pub fn find_add(app: &App, args: &Value) -> Rpc {
    let c = app.db()?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let who = must(args, "supplier")?.to_lowercase();
    let v = pool::suppliers(&c)?
        .into_iter()
        .find(|v| v.name.to_lowercase() == who || v.no.to_lowercase() == who)
        .ok_or_else(|| user("error.no_supplier"))?;
    let (name, url, price) = (must(args, "name")?, s(args, "url"), num(args, "price"));
    if price <= 0.0 {
        return Err(user("error.need_price"));
    }
    let https = |u: &str| u.starts_with("https://") || u.starts_with("http://");
    let f = Found {
        no: opt(args, "no").or_else(|| Some(url.clone()).filter(|u| !u.is_empty())).unwrap_or_else(|| name.clone()),
        name,
        url: Some(url).filter(|u| https(u)).unwrap_or_default(),
        price,
        currency: s(args, "currency").to_uppercase(),
        stock: args["stock"].as_i64(),
        moq: int(args, "min_quantity"),
        options: list(args, "options").into_iter().map(|o| FoundOption { key: o.clone(), name: o, ..Default::default() }).collect(),
        images: list(args, "images").into_iter().filter(|u| https(u)).collect(),
        ..Default::default()
    };
    put_found(&c, &pool, None, &v.id, &f, &mut Got::default())?;
    Ok(json!({ "supplier": v.name, "no": f.no, "name": f.name }))
}

fn read_url(app: &App, args: &Value) -> Rpc {
    let url = must(args, "url")?;
    let host = url::Url::parse(&url)
        .ok()
        .filter(|u| u.scheme().starts_with("http"))
        .and_then(|u| u.host_str().map(String::from))
        .ok_or_else(|| user("error.need_url"))?;
    let c = app.db()?;
    let pool = Pool::load(&c, app.fx(&c)?)?;
    let site = host.trim_start_matches("www.").trim_start_matches("detail.").to_string();
    // The supplier of the last product from the same site.
    let mut guess: Option<String> = db::one(
        &c,
        "SELECT o.supplier_id FROM offers o JOIN suppliers v ON v.id = o.supplier_id WHERE instr(o.url, ?1) > 0 AND v.gone = 0 ORDER BY o.read_at DESC LIMIT 1",
        [&site],
        |r| r.get(0),
    )?;
    drop(c);
    let api = pool.suppliers.values().find(|v| v.way == "api" && (site.contains("domeggook") || site.contains("domeme")));
    let found = match api.and_then(|v| pool::supplier_key(app, &v.id).map(|k| (v, k))) {
        Some((v, key)) => {
            guess = Some(v.id.clone());
            let no: String = url.rsplit('/').next().unwrap_or_default().chars().take_while(char::is_ascii_digit).collect();
            domeggook::item(&*app.http, &key, &no)?
        }
        None => page::read(&*app.http, &url)?,
    };
    let guess = guess.or_else(|| {
        pool.suppliers.values().filter(|v| v.cur == found.currency && v.way == "page").map(|v| v.id.clone()).next()
    });
    Ok(json!({
        "no": found.no, "name": found.name, "seller": found.seller, "price": found.price, "currency": found.currency, "local": found.local_fee,
        "stock": found.stock, "moq": found.moq.max(1), "images": found.images, "url": if found.url.is_empty() { url } else { found.url }, "supplier_id": guess, "site": site,
        "img": match found.image_ok { Some(true) => "ok", Some(false) => "no", None => "ask" },
        "options": found.options.iter().map(|o| json!({ "key": o.key, "name": o.name, "extra": o.extra, "stock": o.stock })).collect::<Vec<_>>(),
    }))
}

fn bulk_template(app: &App) -> Rpc {
    let head: Vec<String> = ["name", "supplier", "no", "price", "options", "moq", "stock", "category", "url", "image"]
        .iter()
        .map(|k| app.t(&format!("sheet.goods.{k}"), &[]))
        .collect();
    let (path, file) = app.out_file(&format!("{}.xlsx", app.t("sheet.goods.file", &[])))?;
    let c = app.db()?;
    let first = pool::suppliers(&c)?.into_iter().next().map(|v| v.name).unwrap_or_default();
    let sample = vec![
        Cell::Text(app.t("sheet.goods.sample_name", &[])),
        Cell::Text(first),
        Cell::Text("A-100".into()),
        Cell::Number(1000.0),
        Cell::Text(app.t("sheet.goods.sample_options", &[])),
        Cell::Number(1.0),
        Cell::Number(0.0),
        Cell::Text(String::new()),
        Cell::Text(String::new()),
        Cell::Text(String::new()),
    ];
    sheet::write(&path, &app.t("sheet.goods.file", &[]), &head, &[sample]).map_err(user)?;
    Ok(json!({ "file": file }))
}

fn bulk_read(app: &App, args: &Value) -> Rpc {
    let table = app.table(args)?;
    let c = app.db()?;
    let suppliers = pool::suppliers(&c)?;
    let rows: Vec<Value> = goods(&table)?
        .iter()
        .map(|r| {
            let v = suppliers.iter().find(|v| v.name.trim() == r.supplier || v.no == r.supplier);
            let bad = if v.is_none() { "supplier" } else if r.found.price <= 0.0 { "price" } else { "" };
            json!({ "name": r.found.name, "supplier": r.supplier, "supplier_id": v.map(|v| &v.id), "no": r.found.no, "price": r.found.price, "url": r.found.url,
                "options": r.found.options.iter().map(|o| &o.name).collect::<Vec<_>>(), "moq": r.found.moq.max(1), "stock": r.stock, "cat": r.category,
                "there": r.found.stock, "images": r.found.images, "bad": bad })
        })
        .collect();
    Ok(json!({ "rows": rows }))
}

fn bulk_add(app: &Arc<App>, args: &Value) -> Rpc {
    let mut c = app.db()?;
    let suppliers = pool::suppliers(&c)?;
    let tx = c.transaction()?;
    let mut n = 0;
    for r in args["rows"].as_array().into_iter().flatten() {
        let Some(v) = opt(r, "supplier_id").and_then(|id| suppliers.iter().find(|v| v.id == id)) else {
            continue;
        };
        let (name, price) = (must(r, "name")?, num(r, "price"));
        if price <= 0.0 {
            continue;
        }
        let mut options = list(r, "options");
        if options.is_empty() {
            options.push(String::new());
        }
        let stock = int(r, "stock").max(0);
        let skus: Vec<NewSku> = options
            .iter()
            .enumerate()
            .map(|(i, o)| NewSku { code: String::new(), name: o.clone(), stock: if i == 0 { stock } else { 0 }, key: o.clone(), extra: 0.0, there: None })
            .collect();
        let offer = NewOffer {
            supplier_id: v.id.clone(),
            no: s(r, "no"),
            url: s(r, "url"),
            price,
            local: v.local,
            intl: v.intl,
            moq: int(r, "moq").max(1),
            stock: r["there"].as_i64(),
        };
        let p = NewProduct { name: name.clone(), raw: name, cat: s(r, "cat"), by_hand: true, ..Default::default() };
        let id = pool::add_product(&tx, p, &skus, Some(&offer))?;
        pool::add_image_urls(&tx, &id, &list(r, "images"))?;
        n += 1;
    }
    tx.commit()?;
    jobs::after(app, "pool.write", |app| Ok(json!({ "n": pool::write_texts(app, None)? })));
    Ok(json!({ "n": n }))
}

pub fn call(app: &Arc<App>, method: &str, args: &Value) -> Rpc {
    match method {
        "finds" => {
            let c = app.db()?;
            let pool = Pool::load(&c, app.fx(&c)?)?;
            Ok(json!(find_rows(&c, &pool)?))
        }
        "find_keep" => keep(app, args),
        "find_state" => {
            let c = app.db()?;
            let (from, to) = if s(args, "state") == "new" { ("dropped", "new") } else { ("new", "dropped") };
            for id in ids(args) {
                c.execute("UPDATE finds SET state = ?2 WHERE id = ?1 AND state = ?3", (&id, to, from))?;
            }
            Ok(Value::Null)
        }
        "find_image" => {
            let c = app.db()?;
            for id in ids(args) {
                c.execute("UPDATE finds SET img = 'ok' WHERE id = ?1", [&id])?;
            }
            Ok(Value::Null)
        }
        "source_save" => source_save(app, args),
        "source_remove" => {
            let c = app.db()?;
            c.execute("DELETE FROM sources WHERE id = ?1", [must(args, "id")?])?;
            Ok(Value::Null)
        }
        "source_on" => {
            let c = app.db()?;
            c.execute("UPDATE sources SET is_on = ?2 WHERE id = ?1", (must(args, "id")?, crate::rpc::yes(args, "on")))?;
            Ok(Value::Null)
        }
        "source_run" => {
            let ids = ids(args);
            app.clone().within(move |app| jobs::run_sources(app, &ids))
        }
        "source_file" => source_file(app, args),
        "read_url" => read_url(app, args),
        "bulk_template" => bulk_template(app),
        "bulk_read" => bulk_read(app, args),
        _ => bulk_add(app, args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_the_same_product_from_a_like_one() {
        assert!(alike("LED 데스크 스탠드 3단 밝기", "LED 데스크 스탠드 3단 밝기조절") > 0.72);
        assert!(alike("스테인리스 텀블러 500ml", "보온 텀블러 750ml 대용량") < 0.72);
        assert_eq!(alike("", ""), 0.0);
    }

    #[test]
    fn reads_goods_by_their_headers() {
        let t = sheet::Table {
            head: ["상품명", "공급처", "공급처 상품번호", "구매가", "옵션", "최소 수량", "창고 재고"].map(String::from).to_vec(),
            rows: vec![["접이식 우산", "한빛상사", "HB-1", "5,200원", "네이비 / 그레이", "2", "7"].map(String::from).to_vec(), vec![String::new(); 7]],
        };
        let rows = goods(&t).unwrap();
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!((r.found.price, r.found.moq, r.stock, r.supplier.as_str()), (5200.0, 2, 7, "한빛상사"));
        assert_eq!(r.found.options.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), ["네이비", "그레이"]);
        assert!(goods(&sheet::Table { head: vec!["이름표".into()], rows: vec![] }).is_err());
    }
}
