//! A day of a shop, from registering a product to sending its invoice number.
use crate::app::App;
use crate::net::{Body, Mock, Req, Resp, ok};
use crate::rpc::lock;
use crate::util::{ago, now};
use crate::{inquiries, jobs, sheet};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Store {
    /// Operations sent, in order.
    asked: Vec<String>,
    orders: Vec<Value>,
    active: bool,
    down: bool,
    variants: Vec<Value>,
}

fn answer(store: &Mutex<Store>, req: &Req) -> Resp {
    if req.url.contains("frankfurter") {
        return ok(json!([
            { "date": "2026-12-24", "base": "KRW", "quote": "CNY", "rate": 0.005 },
            { "date": "2026-12-24", "base": "KRW", "quote": "USD", "rate": 0.0008 },
        ]));
    }
    let Some(Body::Json(sent)) = &req.body else {
        return Resp { status: 404, ..Default::default() };
    };
    let mut s = lock(store);
    if s.down {
        return Resp::default();
    }
    let op = sent["query"].as_str().unwrap().split([' ', '(']).nth(1).unwrap().to_string();
    s.asked.push(op.clone());
    let fine = |root: &str| json!({ root: { "userErrors": [] } });
    let vars = &sent["variables"];
    ok(json!({ "data": match op.as_str() {
        "Find" => json!({ "product": null }),
        "Define" => fine("metafieldDefinitionCreate"),
        "Make" => {
            s.variants = vars["input"]["variants"].as_array().unwrap().iter().map(|v| json!({
                "id": format!("v-{}", v["sku"].as_str().unwrap()), "sku": v["sku"], "price": v["price"], "inventoryPolicy": "DENY", "inventoryQuantity": 0,
                "inventoryItem": { "tracked": false } })).collect();
            s.active = true;
            json!({ "productSet": { "userErrors": [], "product": { "id": "gid://shopify/Product/9", "status": "ACTIVE", "variants": { "pageInfo": { "hasNextPage": false }, "nodes": s.variants } } } })
        }
        "Publications" => json!({ "publications": { "nodes": [{ "id": "web", "supportsFuturePublishing": true, "catalog": { "title": "Online Store" } }] } }),
        "Publish" => fine("publishablePublish"),
        "Status" => {
            s.active = vars["product"]["status"] == "ACTIVE";
            fine("productUpdate")
        }
        "Change" => fine("productVariantsBulkUpdate"),
        "Stock" => json!({ "nodes": [] }),
        "Empty" => fine("inventorySetQuantities"),
        "Orders" => json!({ "orders": { "pageInfo": { "hasNextPage": false }, "edges": s.orders } }),
        "Shipments" => json!({ "order": { "fulfillments": [] } }),
        "Open" => json!({ "order": { "fulfillmentOrders": { "pageInfo": { "hasNextPage": false }, "nodes": [
            { "id": "f1", "status": "OPEN", "assignedLocation": { "location": { "id": "seoul" } },
              "lineItems": { "pageInfo": { "hasNextPage": false }, "nodes": [{ "id": "fl1", "remainingQuantity": 9, "lineItem": { "id": "l-1001" } }] } } ] } } }),
        "Fulfill" => fine("fulfillmentCreate"),
        other => panic!("unexpected {other}"),
    } }))
}

fn order(no: &str, sku: &str, qty: i64, paid: &str) -> Value {
    json!({ "cursor": no, "node": {
        "id": format!("o-{no}"), "name": format!("#{no}"), "createdAt": now(), "updatedAt": now(), "cancelledAt": null, "displayFinancialStatus": paid, "currencyCode": "KRW",
        "note": "문 앞", "email": "jiwoo@example.com", "phone": null,
        "customer": { "id": "customer-1", "firstName": "지우", "lastName": "한", "defaultEmailAddress": null, "defaultPhoneNumber": { "phoneNumber": "010-0000-1204" } },
        "billingAddress": null,
        "shippingAddress": { "firstName": "지우", "lastName": "한", "name": "한지우", "phone": "010-0000-1204", "company": null, "address1": "월드컵로 12", "address2": "101호",
            "city": "마포구", "province": "서울", "country": "South Korea", "countryCodeV2": "KR", "zip": "04001" },
        "lineItems": { "pageInfo": { "hasNextPage": false }, "nodes": [{ "id": format!("l-{no}"), "title": "우산", "variantTitle": "네이비", "sku": sku, "quantity": qty, "currentQuantity": qty,
            "unfulfilledQuantity": qty, "product": null, "variant": null, "originalTotalSet": { "shopMoney": { "amount": (14200 * qty).to_string() } }, "discountAllocations": [] }] },
        "fulfillments": [] } })
}

struct Day {
    app: Arc<App>,
    store: Arc<Mutex<Store>>,
}

impl Day {
    fn start() -> Self {
        let store = Arc::new(Mutex::new(Store::default()));
        let s = store.clone();
        let app = App::test(Box::new(Mock::new(move |r: &Req| answer(&s, r))));
        let day = Day { app, store };
        day.call("base.fx_read", json!({}));
        day
    }

    fn call(&self, name: &str, args: Value) -> Value {
        self.app.call(name, &args).unwrap_or_else(|e| panic!("{name}: {}", e.1))
    }

    fn fails(&self, name: &str, args: Value) -> String {
        self.app.call(name, &args).unwrap_err().1
    }

    fn supplier(&self, name: &str, cur: &str, send: &str) -> String {
        self.call("pool.supplier_save", json!({ "name": name, "cur": cur, "way": "hand", "send": send, "how": "sheet" }))["id"].as_str().unwrap().into()
    }

    fn product(&self, supplier: &str, price: f64, extra: Value) -> Value {
        let mut p = json!({ "name": "접이식 우산", "descr": "가볍다", "img": "ok", "offer": { "supplier_id": supplier, "price": price, "local": 0, "intl": 0, "moq": 1 },
            "skus": [{ "name": "네이비", "stock": 0 }, { "name": "그레이", "stock": 0 }] });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        let id = self.call("pool.save", p)["id"].clone();
        self.call("pool.products", json!({})).as_array().unwrap().iter().find(|p| p["id"] == id).unwrap().clone()
    }

    fn shopify(&self) -> String {
        let c = self.app.db().unwrap();
        c.execute(
            "INSERT INTO channels (id, kind, name, currency, fee, is_on, config, pos) VALUES ('shop', 'shopify', '우리 상점', 'KRW', 3, 1, '{\"store\":\"our-store.myshopify.com\",\"client_id\":\"x\"}', 1)",
            [],
        )
        .unwrap();
        lock(&self.app.tokens).insert("shop".into(), ("key".into(), Instant::now() + Duration::from_secs(600)));
        "shop".into()
    }

    fn lines(&self) -> Vec<Value> {
        self.call("sell.orders", json!({ "from": "2000-01-01" })).as_array().unwrap().clone()
    }

    fn way(&self, code: &str) -> String {
        self.call("base.meta", json!({}))["ways"].as_array().unwrap().iter().find(|w| w["code"] == code).unwrap()["id"].as_str().unwrap().into()
    }
}

#[test]
fn a_supplier_ships_an_order() {
    let d = Day::start();
    let v = d.supplier("이우잡화", "CNY", "direct");
    let p = d.product(&v, 26.0, json!({}));
    assert_eq!(p["cost"], 5200.0);
    let shop = d.shopify();
    let rows = d.call("sell.list_add", json!({ "items": [{ "product_id": p["id"], "channel_id": shop, "price": 14200 }] }));
    assert_eq!((&rows["sent"], &rows["failed"]), (&json!(1), &json!(0)));
    let l = &d.call("sell.listings", json!({}))[0];
    assert_eq!((&l["state"], &l["no"], &l["price_by"]), (&json!("on"), &json!("gid://shopify/Product/9"), &json!("hand")));
    // 14,200 - 5,200 - 3%
    assert_eq!(l["net"], 8574.0);

    let sku = p["skus"][0]["code"].as_str().unwrap();
    lock(&d.store).orders = vec![order("1001", sku, 2, "PAID"), order("1002", sku, 1, "PENDING")];
    assert_eq!(d.call("sell.collect", json!({}))["n"], 1);
    let line = d.lines()[0].clone();
    assert_eq!(d.lines().len(), 1);
    assert_eq!((&line["state"], &line["who"], &line["area"], &line["way_id"]), (&json!("buy"), &json!("한*우"), &json!("서울 마포구"), &json!(d.way("direct"))));
    assert_eq!(line["net"], 28400.0 - 10400.0 - 852.0);
    // The same order again changes nothing.
    assert_eq!(d.call("sell.collect", json!({}))["n"], 0);
    assert_eq!(d.lines().len(), 1);

    let buys = d.call("sell.buys", json!({}));
    assert_eq!((&buys[0]["foreign"], &buys[0]["base"], &buys[0]["state"]), (&json!(52.0), &json!(10400.0), &json!("buy")));
    let text = d.call("sell.buy_sheet", json!({ "supplier_id": v, "ids": [buys[0]["id"]], "as": "text" }));
    assert!(text["text"].as_str().unwrap().contains("한지우\t010-0000-1204\t04001"));
    // The rate paid that day stays with the order.
    d.call("sell.buy_done", json!({ "groups": [{ "supplier_id": v, "rate": 210, "ids": [buys[0]["id"]] }] }));
    assert_eq!((&d.lines()[0]["state"], &d.lines()[0]["cost"]), (&json!("bought"), &json!(10920.0)));

    d.call("sell.track", json!({ "id": buys[0]["id"], "carrier": "CJ대한통운", "track": "600000000001" }));
    assert_eq!(d.lines()[0]["state"], "ship");
    let sent = d.call("sell.send", json!({ "ids": [line["id"]] }));
    assert_eq!((&sent["sent"], &sent["failed"]), (&json!(1), &json!(0)));
    assert_eq!((&d.lines()[0]["state"], &d.lines()[0]["cost"]), (&json!("moving"), &json!(10920.0)));
    assert_eq!(lock(&d.store).asked.iter().filter(|a| *a == "Fulfill").count(), 1);
    // Sending twice does not tell the shop twice.
    assert_eq!(d.call("sell.send", json!({ "ids": [line["id"]] }))["skipped"], 1);
    d.call("sell.done", json!({ "ids": [line["id"]] }));
    assert_eq!(d.lines()[0]["state"], "done");
}

#[test]
fn our_warehouse_ships_what_it_has() {
    let d = Day::start();
    let v = d.supplier("한빛상사", "KRW", "ours");
    let p = d.product(&v, 5200.0, json!({ "skus": [{ "name": "네이비", "stock": 2 }, { "name": "그레이", "stock": 0 }] }));
    let shop = d.shopify();
    d.call("sell.list_add", json!({ "items": [{ "product_id": p["id"], "channel_id": shop, "price": 14200 }] }));
    lock(&d.store).orders = vec![order("1001", p["skus"][0]["code"].as_str().unwrap(), 2, "PAID")];
    d.call("sell.collect", json!({}));
    let line = d.lines()[0].clone();
    assert_eq!((&line["state"], &line["way_id"]), (&json!("ship"), &json!(d.way("ours"))));
    assert_eq!(d.call("sell.buys", json!({})), json!([]));
    d.call("sell.track_set", json!({ "ids": [line["id"]], "track": "600000000002" }));
    assert_eq!(d.call("sell.send", json!({ "ids": [line["id"]] }))["sent"], 1);
    let after = &d.call("pool.products", json!({}))[0]["skus"][0];
    assert_eq!((&after["stock"], &after["sold"]), (&json!(0), &json!(2)));
}

#[test]
fn an_unknown_product_is_joined_once() {
    let d = Day::start();
    let v = d.supplier("한빛상사", "KRW", "direct");
    let p = d.product(&v, 5200.0, json!({}));
    d.shopify();
    lock(&d.store).orders = vec![order("1001", "", 1, "PAID"), order("1002", "", 1, "PAID")];
    d.call("sell.collect", json!({}));
    assert!(d.lines().iter().all(|l| l["state"] == "link"));
    let n = d.call("sell.link", json!({ "id": d.lines()[0]["id"], "product_id": p["id"], "sku_id": p["skus"][0]["id"] }));
    assert_eq!(n["n"], 2);
    assert!(d.lines().iter().all(|l| l["state"] == "buy"));
    lock(&d.store).orders.push(order("1003", "", 1, "PAID"));
    d.call("sell.collect", json!({}));
    assert_eq!(d.lines().iter().filter(|l| l["state"] == "buy").count(), 3);
    // One person in one shop.
    let buyers = d.call("buyers.list", json!({}));
    assert_eq!((buyers.as_array().unwrap().len(), &buyers[0]["count"], &buyers[0]["group"]), (1, &json!(3), &json!("again")));
}

#[test]
fn the_same_name_needs_nobody() {
    let d = Day::start();
    let v = d.supplier("한빛상사", "KRW", "direct");
    let skus = json!([{ "name": "검정 / L" }, { "name": "흰색 / L" }]);
    d.product(&v, 5200.0, json!({ "name": "접이식 우산 (자동)", "skus": skus }));
    let shop = d.call("base.channel_save", json!({ "kind": "naver", "name": "스마트스토어", "currency": "KRW", "values": {} }))["id"].clone();
    let read = |no: u8, name: &str, option: &str| {
        let path = d.app.data().join("orders.csv");
        std::fs::write(&path, format!("상품주문번호,주문번호,구매자명,주문상태,상품명,옵션정보,수량\n{no},{no},한지우,결제완료,{name},{option},1\n")).unwrap();
        d.call("sell.orders_file", json!({ "channel_id": shop, "path": path }))["link"].clone()
    };
    assert_eq!(read(1, "접이식 우산(자동)", "색상: 흰색 / 사이즈: L"), 0);
    assert_eq!(read(2, "접이식 우산(자동)", "검정 L 1개"), 0);
    assert_eq!(read(3, "접이식 우산(자동)", "색상: 회색 / 사이즈: L"), 1);
    assert_eq!(read(4, "접이식 우산", "검정 L"), 1);
    // Two products of one name: a person chooses.
    d.product(&v, 5200.0, json!({ "name": "접이식 우산 자동", "skus": skus }));
    assert_eq!(read(5, "접이식 우산(자동)", "검정 L"), 1);
}

#[test]
fn stops_selling_when_nobody_has_it() {
    let d = Day::start();
    let v = d.supplier("한빛상사", "KRW", "direct");
    let p = d.product(&v, 5200.0, json!({}));
    let shop = d.shopify();
    d.call("sell.list_add", json!({ "items": [{ "product_id": p["id"], "channel_id": shop, "price": 14200 }] }));
    let c = d.app.db().unwrap();
    c.execute("UPDATE offers SET state = 'out', stock = 0", []).unwrap();
    assert_eq!(jobs::run(&d.app, "sell.halt").unwrap()["n"], 1);
    let l = |d: &Day| d.call("sell.listings", json!({}))[0].clone();
    assert_eq!((&l(&d)["state"], &l(&d)["why"], &l(&d)["back"]), (&json!("halt"), &json!("out"), &json!(false)));
    assert!(!lock(&d.store).active);
    // Stock came back: a person decides.
    c.execute("UPDATE offers SET state = 'ok', stock = NULL", []).unwrap();
    jobs::run(&d.app, "sell.halt").unwrap();
    assert_eq!((&l(&d)["state"], &l(&d)["back"]), (&json!("halt"), &json!(true)));
    d.call("sell.resume", json!({ "ids": [l(&d)["id"]] }));
    assert_eq!(l(&d)["state"], "on");
    assert!(lock(&d.store).active);
}

#[test]
fn a_lost_answer_does_not_make_a_product_twice() {
    let d = Day::start();
    let v = d.supplier("한빛상사", "KRW", "direct");
    let p = d.product(&v, 5200.0, json!({}));
    let shop = d.shopify();
    lock(&d.store).down = true;
    d.call("sell.list_add", json!({ "items": [{ "product_id": p["id"], "channel_id": shop, "price": 14200 }] }));
    let l = d.call("sell.listings", json!({}))[0].clone();
    assert_eq!((&l["state"], &l["why"]), (&json!("check"), &json!("late")));
    lock(&d.store).down = false;
    d.call("sell.recheck", json!({ "ids": [l["id"]] }));
    assert_eq!(d.call("sell.listings", json!({}))[0]["state"], "wait");
}

#[test]
fn images_nobody_checked_are_not_sold() {
    let d = Day::start();
    let v = d.supplier("한빛상사", "KRW", "direct");
    let p = d.product(&v, 5200.0, json!({ "img": "ask" }));
    let shop = d.shopify();
    let item = json!({ "items": [{ "product_id": p["id"], "channel_id": shop, "price": 14200 }] });
    assert_eq!(d.fails("sell.list_add", item.clone()), "error.image_ask");
    d.call("pool.image_ok", json!({ "ids": [p["id"]] }));
    assert_eq!(d.call("sell.list_add", item)["sent"], 1);
}

#[test]
fn prices_follow_the_rate_until_someone_types_one() {
    let d = Day::start();
    let v = d.supplier("이우잡화", "CNY", "direct");
    let p = d.product(&v, 26.0, json!({}));
    let c = d.app.db().unwrap();
    c.execute("INSERT INTO channels (id, kind, name, currency, fee, is_on, pos) VALUES ('naver', 'naver', '스마트스토어', 'KRW', 6, 1, 1)", []).unwrap();
    // 5,200 x 2.2 = 11,440 -> 11,500
    let r = d.call("sell.list_add", json!({ "items": [{ "product_id": p["id"], "channel_id": "naver", "price": 11500 }] }));
    assert_eq!(r["file"], 1);
    c.execute("UPDATE fx_rates SET rate = 250 WHERE cur = 'CNY'", []).unwrap();
    d.call("base.price_set", json!({ "times": 2.2, "floor": 3000, "unit": 100 }));
    let l = d.call("sell.listings", json!({}))[0].clone();
    assert_eq!((&l["price"], &l["price_by"]), (&json!(14300.0), &json!("")));
    d.call("sell.price_set", json!({ "id": l["id"], "price": 15000 }));
    c.execute("UPDATE fx_rates SET rate = 200 WHERE cur = 'CNY'", []).unwrap();
    d.call("base.price_set", json!({ "times": 2.2, "floor": 3000, "unit": 100 }));
    assert_eq!(d.call("sell.listings", json!({}))[0]["price"], 15000.0);
    assert_eq!(d.fails("base.base_set", json!({ "currency": "USD" })), "error.base_used");
}

#[test]
fn an_inquiry_finds_its_order() {
    let d = Day::start();
    let v = d.supplier("한빛상사", "KRW", "direct");
    let p = d.product(&v, 5200.0, json!({}));
    d.shopify();
    lock(&d.store).orders = vec![order("1001", p["skus"][0]["code"].as_str().unwrap(), 1, "PAID")];
    d.call("sell.collect", json!({}));
    let c = d.app.db().unwrap();
    c.execute("INSERT INTO jobs (id, is_on) VALUES ('inquiries.draft', 0)", []).unwrap();
    c.execute("INSERT INTO inlets (id, kind, name, created_at) VALUES ('box', 'file', '카카오톡 상담', ?1)", [now()]).unwrap();
    d.call("inquiries.paste", json!({ "inlet_id": "box", "text": "한지우인데요 #1001 언제 와요? 010-0000-1204" }));
    let q = d.call("inquiries.list", json!({}))[0].clone();
    assert_eq!((&q["order"]["no"], &q["who"], &q["product_id"]), (&json!("#1001"), &json!("한*우"), &p["id"]));
    let seen = &inquiries::rows(&c, 10, true).unwrap()[0]["talk"][0]["text"];
    assert_eq!(seen, "[name]인데요 #1001 언제 와요? [phone]");
    d.call("inquiries.draft_set", json!({ "id": q["id"], "text": "확인해 보겠습니다" }));
    assert_eq!(d.fails("inquiries.send", json!({ "id": q["id"], "text": "확인해 보겠습니다" })), "error.not_direct");
    d.call("inquiries.finish", json!({ "id": q["id"], "state": "sent", "text": "확인해 보겠습니다" }));
    let q = d.call("inquiries.list", json!({}))[0].clone();
    assert_eq!((&q["state"], q["talk"].as_array().unwrap().len()), (&json!("sent"), 2));
}

#[test]
fn contacts_leave_when_their_time_is_over() {
    let d = Day::start();
    let v = d.supplier("한빛상사", "KRW", "direct");
    let p = d.product(&v, 5200.0, json!({}));
    d.shopify();
    lock(&d.store).orders = vec![order("1001", p["skus"][0]["code"].as_str().unwrap(), 1, "PAID")];
    d.call("sell.collect", json!({}));
    let c = d.app.db().unwrap();
    let id = d.call("buyers.list", json!({}))[0]["id"].clone();
    assert_eq!(d.call("buyers.contact", json!({ "id": id }))["name"], "한지우");
    c.execute("UPDATE buyers SET last_at = ?1", [ago(chrono::Duration::days(6 * 365))]).unwrap();
    assert_eq!(jobs::run(&d.app, "buyers.erase").unwrap()["n"], 1);
    let left: String = c.query_row("SELECT group_concat(name || tel || email) || (SELECT group_concat(to_name || to_tel || address || zip) FROM orders) FROM buyers", [], |r| r.get(0)).unwrap();
    assert_eq!(left, "");
    assert_eq!(d.lines()[0]["amount"], 14200.0);
}

#[test]
fn two_shops_one_person() {
    let d = Day::start();
    let c = d.app.db().unwrap();
    let who = |ext: &str| crate::link::Person { ext_id: ext.into(), name: "한지우".into(), tel: "010-0000-1204".into(), email: String::new() };
    let a = crate::buyers::find_or_add(&c, "one", &who("a"), &now()).unwrap();
    let b = crate::buyers::find_or_add(&c, "two", &who("b"), &now()).unwrap();
    assert_ne!(a, b);
    let same = d.call("buyers.same", json!({}));
    assert_eq!(same[0]["by"], json!(["name", "tel"]));
    d.call("buyers.not_same", json!({ "a": a, "b": b }));
    assert_eq!(d.call("buyers.same", json!({})), json!([]));
    c.execute("DELETE FROM not_same", []).unwrap();
    d.call("buyers.merge", json!({ "keep": a, "gone": b }));
    assert_eq!(d.call("buyers.list", json!({})).as_array().unwrap().len(), 1);
    assert_eq!(crate::buyers::find_or_add(&c, "two", &who("b"), &now()).unwrap(), a);
}

#[test]
fn the_first_screen_has_everything_before_anything_is_made() {
    let d = Day::start();
    let m = d.call("base.meta", json!({}));
    assert_eq!((&m["base"], &m["base_locked"]), (&json!("KRW"), &json!(false)));
    assert_eq!((m["ways"].as_array().unwrap().len(), m["rules"].as_array().unwrap().len(), m["jobs"].as_array().unwrap().len()), (3, 3, 15));
    let h = d.call("base.home", json!({}));
    assert_eq!((&h["orders"], &h["start"]["channel"]), (&json!(0), &json!(false)));
    for (section, methods) in crate::app::METHODS {
        for m in *methods {
            if let Err(e) = d.app.call(&format!("{section}.{m}"), &json!({})) {
                assert!(e.1.starts_with("error."), "{section}.{m}: {}", e.1);
            }
        }
    }
}

#[test]
fn a_shop_without_an_api_works_with_files() {
    let d = Day::start();
    let v = d.supplier("한빛상사", "KRW", "ours");
    let p = d.product(&v, 5200.0, json!({ "skus": [{ "name": "네이비", "stock": 9 }] }));
    let shop = d.call("base.channel_save", json!({ "kind": "naver", "name": "스마트스토어", "seller": "umbrella", "currency": "KRW", "values": {} }))["id"].clone();
    let put = |name: &str, text: String| {
        let path = d.app.data().join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_string()
    };
    let code = p["skus"][0]["code"].as_str().unwrap();
    let orders = |state: &str| {
        format!(
            "상품주문번호,주문번호,구매자명,수취인명,주문상태,상품명,옵션정보,옵션관리코드,수량,최종 상품별 총 주문금액,수취인연락처1,통합배송지,우편번호\n\
             \"2026122600000011\",\"2026122600000001\",한지우,한지우,결제완료,접이식 우산,네이비,{code},1,14200,010-0000-1204,서울 마포구 월드컵로 12,04001\n\
             \"2026122600000022\",\"2026122600000002\",서도윤,서도윤,{state},접이식 우산,네이비,{code},1,14200,010-0000-3391,서울 성동구 왕십리로 5,04766\n"
        )
    };
    let read = |state: &str| d.call("sell.orders_file", json!({ "channel_id": shop, "path": put("orders.csv", orders(state)) }));
    assert_eq!(read("입금대기")["new"], 1);
    assert_eq!(read("결제완료")["new"], 1);

    let mail = "주문번호,택배사,송장번호\n2026122600000001,CJ대한통운,680000000012\n2026999900000009,CJ대한통운,680000000013\n";
    let got = d.call("sell.invoice_file", json!({ "path": put("invoices.csv", mail.into()) }));
    assert_eq!((&got["n"], &got["missed"]), (&json!(1), &json!(1)));
    let got = d.call("sell.invoice_file", json!({ "path": put("invoices.csv", mail.into()) }));
    assert_eq!((&got["n"], &got["known"], &got["missed"]), (&json!(0), &json!(1), &json!(1)));
    let line = d.lines().into_iter().find(|l| l["track"] != "").unwrap();
    assert_eq!(d.call("sell.send", json!({ "ids": [line["id"]] }))["file"][0]["n"], 1);
    let file = d.call("sell.sent_file", json!({ "channel_id": shop }));
    let sheet = crate::sheet::read(&d.app.data().join(file["file"].as_str().unwrap()), None).unwrap();
    assert_eq!(sheet.rows[0][..4], ["2026122600000011", "택배,등기,소포", "CJ대한통운", "680000000012"]);

    d.app.db().unwrap().execute("INSERT INTO jobs (id, is_on) VALUES ('inquiries.draft', 0)", []).unwrap();
    let inlet = d.call("inquiries.inlet_save", json!({ "kind": "file", "name": "스마트스토어 문의", "values": { "url": "https://sell.smartstore.naver.com", "mall": "naver" } }))["id"].clone();
    let asks = "문의번호,문의일시,주문번호,상품명,구매자ID,문의내용\n77,2026-12-26 10:00,2026122600000002,접이식 우산,do**,언제 오나요\n";
    assert_eq!(d.call("inquiries.file", json!({ "inlet_id": inlet, "path": put("asks.csv", asks.into()) }))["n"], 1);
    assert_eq!(d.call("inquiries.list", json!({}))[0]["order"]["no"], "2026122600000002");
    // Names and addresses do not stay behind in the files.
    assert!(["orders.csv", "invoices.csv", "asks.csv"].iter().all(|f| !d.app.data().join(f).exists()));
}

/// What we write in one language we read back, and a shop without its own form speaks the app's language.
#[test]
fn files_go_out_and_come_back_in_every_language() {
    let d = Day::start();
    let v = d.supplier("이우잡화", "CNY", "direct");
    let p = d.product(&v, 26.0, json!({}));
    let shop = d.call("base.channel_save", json!({ "kind": "sheet", "name": "Other", "currency": "KRW", "values": {} }))["id"].clone();
    d.call("sell.list_add", json!({ "items": [{ "product_id": p["id"], "channel_id": shop, "price": 14200 }] }));
    let file = |x: &Value| d.app.data().join(x.as_str().unwrap()).to_str().unwrap().to_string();
    let heads = |path: &str| sheet::read(std::path::Path::new(path), None).unwrap();
    let drop = |name: String, t: &sheet::Table| {
        let path = d.app.data().join(name);
        let cells = |r: &Vec<String>| r.iter().map(|c| sheet::Cell::Text(c.clone())).collect::<Vec<_>>();
        sheet::write(&path, "x", &t.head, &t.rows.iter().map(cells).collect::<Vec<_>>()).unwrap();
        path.to_str().unwrap().to_string()
    };
    let sku = p["skus"][0]["code"].as_str().unwrap();
    for (n, lang) in crate::LANGS.iter().enumerate() {
        d.app.speak(lang);
        let form = file(&d.call("collect.bulk_template", json!({}))["file"]);
        let mut t = heads(&form);
        assert_eq!(t.head.len(), 10, "{lang}");
        t.rows = vec![["Lamp", "이우잡화", "Z-9", "12.5", "Red, Blue", "3", "40", "Light", "https://a.example/p", "https://a.example/i.jpg"].map(String::from).to_vec()];
        let row = d.call("collect.bulk_read", json!({ "path": drop(format!("form-{lang}.xlsx"), &t) }))["rows"][0].clone();
        assert_eq!(
            (&row["name"], &row["supplier"], &row["no"], &row["price"], &row["options"], &row["moq"], &row["there"], &row["cat"], &row["url"], &row["images"]),
            (&json!("Lamp"), &json!("이우잡화"), &json!("Z-9"), &json!(12.5), &json!(["Red", "Blue"]), &json!(3), &json!(40), &json!("Light"), &json!("https://a.example/p"), &json!(["https://a.example/i.jpg"])),
            "{lang}"
        );

        // An order in this language, the order sheet for its supplier, and the sheet with a tracking number in it.
        let t = |k: &str| d.app.t(k, &[]);
        let no = format!("R-{n}");
        let order = sheet::Table {
            head: ["sheet.ship.order_no", "sheet.ship.to_name", "sheet.ship.to_tel", "sheet.ship.zip", "sheet.ship.address", "sheet.buy.name", "sheet.col.sku", "sheet.ship.qty", "sheet.col.price"].map(t).to_vec(),
            rows: vec![[&no, "한지우", "010-0000-1204", "04001", "서울 마포구 1", "접이식 우산", sku, "2", "14200"].map(String::from).to_vec()],
        };
        assert_eq!(d.call("sell.orders_file", json!({ "channel_id": shop, "path": drop(format!("orders-{lang}.xlsx"), &order) }))["new"], 1, "{lang}");
        let line = d.lines().into_iter().find(|l| l["no"] == json!(no)).unwrap();
        assert_eq!((&line["qty"], &line["amount"], &line["state"]), (&json!(2), &json!(28400.0), &json!("buy")), "{lang}");
        let buy = d.call("sell.buys", json!({})).as_array().unwrap().iter().find(|b| b["state"] == "buy").unwrap().clone();
        let mut back = heads(&file(&d.call("sell.buy_sheet", json!({ "supplier_id": v, "ids": [buy["id"]] }))["file"]));
        d.call("sell.buy_done", json!({ "groups": [{ "supplier_id": v, "rate": 200, "ids": [buy["id"]] }] }));
        let last = back.head.len() - 1;
        back.rows[0].resize(last + 1, String::new());
        back.rows[0][last - 1] = "CJ대한통운".into();
        back.rows[0][last] = format!("60000000010{n}");
        assert_eq!(d.call("sell.invoice_file", json!({ "path": drop(format!("back-{lang}.xlsx"), &back) }))["n"], 1, "{lang}");
        d.call("sell.send", json!({ "ids": [line["id"]] }));
        let sent = heads(&file(&d.call("sell.sent_file", json!({ "channel_id": shop, "ids": [line["id"]] }))["file"]));
        assert_eq!(sent.head, ["sheet.ship.order_no", "sheet.col.line_no", "sheet.col.courier", "sheet.col.track"].map(t), "{lang}");
        assert_eq!(sent.rows[0][3], format!("60000000010{n}"), "{lang}");
    }
}

#[test]
fn a_wrong_address_is_told_as_one() {
    let d = Day::start();
    let shop = json!({ "kind": "shopify", "values": { "store": "no-such-store", "client_id": "a", "client_secret": "b" } });
    let desk = json!({ "kind": "freshdesk", "values": { "domain": "no-such-desk", "api_key": "k" } });
    assert_eq!(d.fails("base.channel_save", shop.clone()), "error.store");
    assert_eq!(d.fails("base.channel_check", shop), "error.store");
    assert_eq!(d.fails("inquiries.inlet_save", desk), "error.domain");
    assert_eq!(d.call("base.meta", json!({}))["channels"], json!([]));
}
