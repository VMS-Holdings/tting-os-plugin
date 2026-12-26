use super::*;
use crate::net::{Mock, Resp, ok};
use std::sync::Mutex;

const PRODUCT: &str = "gid://shopify/Product/9";

/// Operation name and variables of every query, and the body of every upload.
type Log = Mutex<Vec<(String, Value)>>;

/// `answer` gets the operation name and its variables and gives the whole JSON answer; `Null` is no answer at all.
fn mock<'a>(
    log: &'a Log,
    answer: impl Fn(&str, &Value) -> Value + Send + Sync + 'a,
) -> Mock<impl Fn(&Req) -> Resp + Send + Sync + 'a> {
    Mock::new(move |req: &Req| {
        let Some(Body::Json(sent)) = &req.body else {
            let Some(Body::Bytes(mime, bytes)) = &req.body else {
                panic!("unexpected request to {}", req.url)
            };
            let upload =
                json!({ "url": req.url, "headers": req.headers, "mime": mime, "bytes": bytes });
            log.lock().unwrap().push((req.method.to_string(), upload));
            return Resp {
                status: 200,
                ..Default::default()
            };
        };
        assert_eq!(
            req.url,
            "https://our-store.myshopify.com/admin/api/2026-10/graphql.json"
        );
        assert_eq!(
            req.headers,
            [("X-Shopify-Access-Token".to_string(), "key".to_string())]
        );
        let name = sent["query"]
            .as_str()
            .unwrap()
            .split([' ', '('])
            .nth(1)
            .unwrap();
        log.lock()
            .unwrap()
            .push((name.to_string(), sent["variables"].clone()));
        match answer(name, &sent["variables"]) {
            Value::Null => Resp::default(),
            v => ok(v),
        }
    })
}

fn shop(http: &dyn Http) -> Shop<'_> {
    Shop {
        http,
        store: "our-store".into(),
        token: "key".into(),
    }
}

fn data(v: Value) -> Value {
    json!({ "data": v })
}

fn asked(log: &Log, name: &str) -> Vec<Value> {
    log.lock()
        .unwrap()
        .iter()
        .filter(|(n, _)| n == name)
        .map(|(_, v)| v.clone())
        .collect()
}

fn names(log: &Log) -> Vec<String> {
    log.lock().unwrap().iter().map(|(n, _)| n.clone()).collect()
}

fn variant(id: &str, sku: &str, price: &str) -> Value {
    json!({
        "id": id, "sku": sku, "price": price, "inventoryPolicy": "DENY", "inventoryQuantity": 0,
        "inventoryItem": { "tracked": false },
    })
}

fn product(status: &str, variants: Value) -> Value {
    json!({ "id": PRODUCT, "status": status, "variants": { "pageInfo": { "hasNextPage": false }, "nodes": variants } })
}

/// The steps around making a product that go well.
fn usual(name: &str) -> Value {
    data(match name {
        "Define" => json!({ "metafieldDefinitionCreate": { "userErrors": [] } }),
        "Publications" => json!({ "publications": { "nodes": [
            { "id": "pub-pos", "supportsFuturePublishing": false, "catalog": { "title": "Point of Sale" } },
            { "id": "pub-web", "supportsFuturePublishing": true, "catalog": { "title": "온라인 스토어" } },
        ] } }),
        "Publish" => json!({ "publishablePublish": { "userErrors": [] } }),
        "Status" => json!({ "productUpdate": { "userErrors": [] } }),
        "Change" => json!({ "productVariantsBulkUpdate": { "userErrors": [] } }),
        "Empty" => json!({ "inventorySetQuantities": { "userErrors": [] } }),
        "Fulfill" => json!({ "fulfillmentCreate": { "userErrors": [] } }),
        "Find" => json!({ "product": null }),
        other => panic!("unexpected {other}"),
    })
}

fn no_definition() -> Value {
    json!({
        "data": { "product": null },
        "errors": [{
            "message": "Metafield definition of type 'id' is required when using custom ids.",
            "path": ["product"],
            "extensions": { "code": "NOT_FOUND" },
        }],
    })
}

fn draft(variants: Vec<DraftVariant>, media: Vec<Media>) -> Draft {
    Draft {
        code: "P000117".into(),
        title: "캠핑 랜턴".into(),
        html: "<p>밝다</p>".into(),
        category: "캠핑".into(),
        vendor: String::new(),
        option_name: "색상".into(),
        variants,
        media,
    }
}

fn option(sku: &str, option: &str, price: f64) -> DraftVariant {
    DraftVariant {
        sku: sku.into(),
        option: option.into(),
        price,
    }
}

fn code() -> Value {
    json!({ "customId": { "namespace": "tting_shop", "key": "code", "value": "P000117" } })
}

#[test]
fn takes_any_way_of_writing_the_store() {
    for s in [
        "our-store",
        " Our-Store.myshopify.com ",
        "https://our-store.myshopify.com/",
        "https://our-store.myshopify.com/admin/products?x=1",
        "https://admin.shopify.com/store/our-store/orders",
    ] {
        assert_eq!(domain(s).as_deref(), Ok("our-store.myshopify.com"), "{s}");
    }
    for s in [
        "",
        "our-store.com",
        "https://evil.com/our-store.myshopify.com",
        "a.b.myshopify.com",
        "x@y.myshopify.com",
    ] {
        assert!(matches!(domain(s), Err(Fail::Said(_))), "{s}");
    }
}

#[test]
fn gets_a_token() {
    let http = Mock::new(|req: &Req| {
        let Some(Body::Form(form)) = &req.body else {
            panic!()
        };
        let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            form,
            [
                ("grant_type", "client_credentials"),
                ("client_id", "id"),
                ("client_secret", "secret")
            ]
        );
        ok(json!({ "access_token": "key", "scope": "write_products", "expires_in": 86399 }))
    });
    let t = token(&http, "https://our-store.myshopify.com/", "id ", "secret").unwrap();
    assert_eq!((t.access.as_str(), t.lasts), ("key", 86399));
    assert_eq!(
        *http.asked.lock().unwrap(),
        ["POST https://our-store.myshopify.com/admin/oauth/access_token"]
    );

    for status in [400, 401] {
        let http = Mock::new(move |_: &Req| Resp {
            status,
            ..Default::default()
        });
        assert_eq!(
            token(&http, "our-store", "id", "secret").err(),
            Some(Fail::Auth)
        );
    }
    let http = Mock::new(|_: &Req| panic!("the secret must not leave"));
    assert!(matches!(
        token(&http, "shop.example.com", "id", "secret").err(),
        Some(Fail::Said(_))
    ));
}

#[test]
fn tells_which_scopes_are_missing() {
    let log = Log::default();
    let http = mock(&log, |_, _| {
        let scopes = [
            "write_products",
            "read_products",
            "write_orders",
            "read_publications",
            "write_inventory",
        ];
        data(json!({
            "shop": { "name": "우리 상점", "currencyCode": "KRW" },
            "currentAppInstallation": { "accessScopes": scopes.map(|s| json!({ "handle": s })) },
        }))
    });
    let about = shop(&http).about().unwrap();
    assert_eq!(
        (about.name.as_str(), about.currency.as_str()),
        ("우리 상점", "KRW")
    );
    assert_eq!(
        about.missing,
        [
            "write_publications",
            "read_customers",
            "write_merchant_managed_fulfillment_orders"
        ]
    );
}

#[test]
fn makes_a_product_with_options_and_images() {
    let log = Log::default();
    let http = mock(&log, |name, _| match name {
        "Find" => no_definition(),
        "Uploads" => data(
            json!({ "stagedUploadsCreate": { "userErrors": [], "stagedTargets": [{
            "url": "https://uploads.example/a.png?sign=1",
            "resourceUrl": "https://uploads.example/a.png",
            "parameters": [{ "name": "content_type", "value": "image/png" }, { "name": "acl", "value": "private" }],
        }] } }),
        ),
        "Make" => {
            let made = product(
                "ACTIVE",
                json!([
                    variant("v1", "P000117-01", "14200"),
                    variant("v2", "P000117-02", "9.80")
                ]),
            );
            data(json!({ "productSet": { "product": made, "userErrors": [] } }))
        }
        other => usual(other),
    });
    let mut d = draft(
        vec![
            option("P000117-01", "검정", 14200.0),
            option("P000117-02", " 흰색 ", 9.8),
        ],
        vec![
            Media::File {
                name: "a.png".into(),
                mime: "image/png".into(),
                bytes: vec![1, 2, 3],
            },
            Media::Url("https://img.example/b.jpg".into()),
        ],
    );
    d.vendor = "우리 상점".into();
    let made = shop(&http).create(&d).unwrap();

    assert_eq!(
        names(&log),
        [
            "Find",
            "Define",
            "Uploads",
            "PUT",
            "Make",
            "Publications",
            "Publish"
        ]
    );
    assert_eq!(asked(&log, "Find"), [json!({ "by": code() })]);
    let definition = &asked(&log, "Define")[0]["definition"];
    assert_eq!(
        (&definition["type"], &definition["ownerType"]),
        (&json!("id"), &json!("PRODUCT"))
    );
    assert_eq!(
        asked(&log, "Uploads")[0]["input"],
        json!([{ "resource": "IMAGE", "filename": "a.png", "mimeType": "image/png", "httpMethod": "PUT" }])
    );
    assert_eq!(
        asked(&log, "PUT")[0],
        json!({
            "url": "https://uploads.example/a.png?sign=1",
            "headers": [["content_type", "image/png"], ["acl", "private"]],
            "mime": "image/png",
            "bytes": [1, 2, 3],
        })
    );
    assert_eq!(
        asked(&log, "Make")[0],
        json!({
            "by": code(),
            "input": {
                "title": "캠핑 랜턴",
                "descriptionHtml": "<p>밝다</p>",
                "productType": "캠핑",
                "vendor": "우리 상점",
                "status": "ACTIVE",
                "metafields": [{ "namespace": "tting_shop", "key": "code", "value": "P000117", "type": "id" }],
                "files": [
                    { "originalSource": "https://uploads.example/a.png", "contentType": "IMAGE", "alt": "캠핑 랜턴" },
                    { "originalSource": "https://img.example/b.jpg", "contentType": "IMAGE", "alt": "캠핑 랜턴" },
                ],
                "productOptions": [
                    { "name": "색상", "position": 1, "values": [{ "name": "검정" }, { "name": "흰색" }] },
                ],
                "variants": [
                    {
                        "optionValues": [{ "optionName": "색상", "name": "검정" }], "sku": "P000117-01",
                        "price": "14200", "inventoryPolicy": "DENY", "inventoryItem": { "tracked": false },
                    },
                    {
                        "optionValues": [{ "optionName": "색상", "name": "흰색" }], "sku": "P000117-02",
                        "price": "9.8", "inventoryPolicy": "DENY", "inventoryItem": { "tracked": false },
                    },
                ],
            },
        })
    );
    assert_eq!(
        asked(&log, "Publish")[0],
        json!({ "id": PRODUCT, "input": [{ "publicationId": "pub-web" }] })
    );
    assert_eq!(made.product, PRODUCT);
    assert_eq!(
        made.admin_url,
        "https://our-store.myshopify.com/admin/products/9"
    );
    assert!(made.active);
    assert_eq!(
        made.variants[1],
        MadeVariant {
            ext_id: "v2".into(),
            sku: "P000117-02".into(),
            price: 9.8,
            on: true
        }
    );
}

#[test]
fn makes_a_product_without_options() {
    let log = Log::default();
    let http = mock(&log, |name, _| match name {
        "Define" => data(json!({ "metafieldDefinitionCreate": {
            "userErrors": [{ "message": "Key is in use for Product metafields.", "code": "TAKEN" }],
        } })),
        "Make" => data(json!({ "productSet": {
            "product": product("ACTIVE", json!([variant("v1", "P000117", "14200")])), "userErrors": [],
        } })),
        other => usual(other),
    });
    shop(&http)
        .create(&draft(vec![option("P000117", "", 14200.0)], vec![]))
        .unwrap();
    let input = &asked(&log, "Make")[0]["input"];
    assert_eq!(
        input["productOptions"],
        json!([{ "name": "Title", "position": 1, "values": [{ "name": "Default Title" }] }])
    );
    assert_eq!(
        input["variants"][0]["optionValues"],
        json!([{ "optionName": "Title", "name": "Default Title" }])
    );
    assert_eq!(input["files"], json!([]));
    assert!(input.get("vendor").is_none());
    assert!(asked(&log, "Uploads").is_empty());
}

#[test]
fn does_not_make_the_same_code_twice() {
    let log = Log::default();
    let there = Mutex::new(false);
    let down = Mutex::new(true);
    let http = mock(&log, |name, _| match name {
        "Find" if *there.lock().unwrap() => {
            data(json!({ "product": product("DRAFT", json!([variant("v1", "P000117", "14200")])) }))
        }
        "Make" => {
            *there.lock().unwrap() = true;
            Value::Null
        }
        "Publish" if std::mem::take(&mut *down.lock().unwrap()) => Value::Null,
        other => usual(other),
    });
    let d = draft(vec![option("P000117", "", 14200.0)], vec![]);
    // The product was made but the answer never came, then publishing broke off as well.
    assert_eq!(shop(&http).create(&d), Err(Fail::Network));
    assert_eq!(shop(&http).create(&d), Err(Fail::Network));
    let made = shop(&http).create(&d).unwrap();
    assert_eq!((made.product.as_str(), made.active), (PRODUCT, true));
    assert_eq!(asked(&log, "Make").len(), 1);
    assert_eq!(asked(&log, "Publish").len(), 2);
    assert_eq!(
        asked(&log, "Status")[0],
        json!({ "product": { "id": PRODUCT, "status": "ACTIVE" } })
    );
}

#[test]
fn tells_why_a_product_was_not_made() {
    let log = Log::default();
    let http = mock(&log, |name, _| match name {
        "Make" => data(json!({ "productSet": {
            "product": null, "userErrors": [{ "message": "Title can't be blank" }, { "message": "Price is not a number" }],
        } })),
        other => usual(other),
    });
    let made = shop(&http).create(&draft(vec![option("P000117", "", 1.0)], vec![]));
    assert_eq!(
        made,
        Err(Fail::Said(
            "Title can't be blank / Price is not a number".into()
        ))
    );
}

#[test]
fn reads_every_variant_and_whether_it_sells() {
    let log = Log::default();
    let http = mock(&log, |name, vars| match name {
        "Read" if vars["id"] == PRODUCT => {
            let state = |id: &str, policy: &str, quantity: i64, tracked: bool| {
                let mut v = variant(id, id, "1");
                v["inventoryPolicy"] = json!(policy);
                v["inventoryQuantity"] = json!(quantity);
                v["inventoryItem"]["tracked"] = json!(tracked);
                v
            };
            let mut p = product(
                "DRAFT",
                json!([
                    state("untracked", "DENY", -4, false),
                    state("sold out", "DENY", 0, true),
                    state("own stock", "DENY", 3, true),
                ]),
            );
            p["variants"]["pageInfo"] = json!({ "hasNextPage": true, "endCursor": "c1" });
            data(json!({ "product": p }))
        }
        "Read" => data(json!({ "product": null })),
        "Variants" => {
            assert_eq!(vars, &json!({ "id": PRODUCT, "after": "c1" }));
            let mut v = variant("oversold", "oversold", "1");
            v["inventoryPolicy"] = json!("CONTINUE");
            v["inventoryItem"]["tracked"] = json!(true);
            data(
                json!({ "product": { "variants": { "pageInfo": { "hasNextPage": false }, "nodes": [v] } } }),
            )
        }
        other => panic!("unexpected {other}"),
    });
    let made = shop(&http).read(PRODUCT).unwrap().unwrap();
    assert!(!made.active);
    let on: Vec<(&str, bool)> = made
        .variants
        .iter()
        .map(|v| (v.sku.as_str(), v.on))
        .collect();
    assert_eq!(
        on,
        [
            ("untracked", true),
            ("sold out", false),
            ("own stock", true),
            ("oversold", true)
        ]
    );
    assert_eq!(shop(&http).read("gid://shopify/Product/1"), Ok(None));
}

#[test]
fn changes_prices_and_status() {
    let log = Log::default();
    let http = mock(&log, |name, _| usual(name));
    let prices: Vec<(String, f64)> = (0..251)
        .map(|i| (format!("v{i}"), 1000.0 + 0.1 * 3.0))
        .collect();
    shop(&http).set_prices(PRODUCT, &prices).unwrap();
    let sent = asked(&log, "Change");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["variants"].as_array().unwrap().len(), 250);
    assert_eq!(
        sent[1],
        json!({ "id": PRODUCT, "variants": [{ "id": "v250", "price": "1000.3" }] })
    );

    shop(&http).set_active(PRODUCT, false).unwrap();
    assert_eq!(
        asked(&log, "Status"),
        [json!({ "product": { "id": PRODUCT, "status": "DRAFT" } })]
    );

    let http = mock(&log, |_, _| {
        data(
            json!({ "productVariantsBulkUpdate": { "userErrors": [{ "message": "Product does not exist" }] } }),
        )
    });
    let failed = shop(&http).set_prices(PRODUCT, &[("v1".into(), 1.0)]);
    assert_eq!(failed, Err(Fail::Said("Product does not exist".into())));
}

#[test]
fn shows_single_variants_as_sold_out() {
    let log = Log::default();
    let level = |place: &str, n: i64| json!({ "location": { "id": place }, "quantities": [{ "quantity": n }] });
    let http = mock(&log, move |name, vars| match name {
        "Stock" => {
            assert_eq!(vars, &json!({ "ids": ["v1", "v3"] }));
            let item = |id: &str, more: bool, levels: Value| {
                let page = json!({ "hasNextPage": more, "endCursor": "c1" });
                json!({ "inventoryItem": { "id": id, "inventoryLevels": { "pageInfo": page, "nodes": levels } } })
            };
            data(json!({ "nodes": [
                item("i1", true, json!([level("seoul", 5), level("busan", -2)])),
                item("i3", false, json!([level("seoul", 0)])),
            ] }))
        }
        "Levels" => {
            assert_eq!(vars, &json!({ "id": "i1", "after": "c1" }));
            let levels =
                json!({ "pageInfo": { "hasNextPage": false }, "nodes": [level("jeju", 1)] });
            data(json!({ "inventoryItem": { "inventoryLevels": levels } }))
        }
        other => usual(other),
    });
    let shop = shop(&http);
    shop.set_variants_on(
        PRODUCT,
        &[
            ("v1".into(), false),
            ("v2".into(), true),
            ("v3".into(), false),
        ],
    )
    .unwrap();
    let state = |id: &str, tracked: bool| json!({ "id": id, "inventoryPolicy": "DENY", "inventoryItem": { "tracked": tracked } });
    assert_eq!(
        asked(&log, "Change"),
        [
            json!({ "id": PRODUCT, "variants": [state("v1", true), state("v2", false), state("v3", true)] })
        ]
    );
    let empty = asked(&log, "Empty");
    let zero = |place: &str| json!({ "inventoryItemId": "i1", "locationId": place, "quantity": 0, "changeFromQuantity": null });
    assert_eq!(
        empty[0]["input"],
        json!({ "name": "available", "reason": "correction", "quantities": [zero("seoul"), zero("jeju")] })
    );
    assert!(!text(&empty[0]["key"]).is_empty());

    log.lock().unwrap().clear();
    shop.set_variants_on(PRODUCT, &[("v1".into(), true)])
        .unwrap();
    assert_eq!(names(&log), ["Change"]);
}

fn money(v: &str) -> Value {
    json!({ "shopMoney": { "amount": v } })
}

fn item(id: &str, quantity: i64, current: i64, unsent: i64) -> Value {
    json!({
        "id": id, "title": "캠핑 랜턴", "variantTitle": "검정", "sku": "P000117-01",
        "quantity": quantity, "currentQuantity": current, "unfulfilledQuantity": unsent,
        "product": { "id": PRODUCT }, "variant": { "id": "v1" },
        "originalTotalSet": money("30000.0"),
        "discountAllocations": [
            { "allocatedAmountSet": money("2000.0") },
            { "allocatedAmountSet": money("1000.0") },
        ],
    })
}

fn order(id: &str, at: &str, lines: Value) -> Value {
    json!({ "cursor": format!("after {id}"), "node": {
        "id": id, "name": "#1001", "createdAt": at, "updatedAt": at, "cancelledAt": null, "displayFinancialStatus": "PAID", "currencyCode": "KRW",
        "note": "문 앞에 두세요", "email": "buyer@example.com", "phone": null,
        "customer": {
            "id": "customer", "firstName": "길동", "lastName": "홍",
            "defaultEmailAddress": null, "defaultPhoneNumber": { "phoneNumber": "+821000000000" },
        },
        "billingAddress": null,
        "shippingAddress": {
            "firstName": "Jane", "lastName": "Doe", "name": "Jane Doe", "phone": "+821011111111", "company": null,
            "address1": "테헤란로 1", "address2": "101호", "city": "강남구", "province": "서울", "country": "South Korea",
            "countryCodeV2": "KR", "zip": "06100",
        },
        "lineItems": { "pageInfo": { "hasNextPage": false }, "nodes": lines },
        "fulfillments": [],
    } })
}

fn page(more: bool, edges: Vec<Value>) -> Value {
    data(json!({ "orders": { "pageInfo": { "hasNextPage": more }, "edges": edges } }))
}

/// A cursor in the middle of reading.
fn from(since: &str) -> Value {
    json!({ "made": "2026-11-26T00:00:00Z", "since": since, "after": null })
}

#[test]
fn reads_orders_page_by_page() {
    let log = Log::default();
    let http = mock(&log, |_, vars| match vars["after"].as_str() {
        None => page(
            true,
            vec![
                order("o1", "2026-12-20T01:00:00Z", json!([item("l1", 3, 3, 3)])),
                // Older than the first read goes back, only changed lately.
                order("old", "2026-10-01T00:00:00Z", json!([])),
            ],
        ),
        Some("after old") => page(
            false,
            vec![order(
                "o2",
                "2026-12-20T02:00:00Z",
                json!([item("l2", 1, 1, 1)]),
            )],
        ),
        other => panic!("{other:?}"),
    });
    let shop = shop(&http);
    let (first, cursor, more) = shop.orders(&Value::Null).unwrap();
    assert!(more);
    assert_eq!(first.len(), 1);
    let start = text(&cursor["made"]);
    let days = (chrono::Utc::now() - util::read_time(&start).unwrap()).num_days();
    assert_eq!(days, 30);
    let sent = &asked(&log, "Orders")[0];
    assert_eq!((&sent["first"], &sent["after"]), (&json!(50), &Value::Null));
    assert_eq!(sent["query"], format!("updated_at:>='{start}'"));

    let (second, cursor, more) = shop.orders(&cursor).unwrap();
    assert!(!more);
    assert_eq!(second[0].ext_id, "o2");
    assert_eq!(asked(&log, "Orders")[1]["query"], sent["query"]);
    assert_eq!(
        cursor,
        json!({ "made": start, "since": "2026-12-20T01:50:00Z", "after": null })
    );
}

#[test]
fn keeps_its_place_when_nothing_changed() {
    let log = Log::default();
    let http = mock(&log, |_, _| page(false, vec![]));
    let cursor = from("2026-12-20T00:00:00Z");
    assert_eq!(shop(&http).orders(&cursor), Ok((vec![], cursor, false)));
}

#[test]
fn reads_what_an_order_says() {
    let log = Log::default();
    let http = mock(&log, |_, _| {
        page(
            false,
            vec![order(
                "o1",
                "2026-12-20T10:00:00+09:00",
                json!([item("l1", 3, 3, 3)]),
            )],
        )
    });
    let (orders, ..) = shop(&http).orders(&from("2026-12-01T00:00:00Z")).unwrap();
    let expected = Order {
        ext_id: "o1".into(),
        no: "#1001".into(),
        at: "2026-12-20T01:00:00Z".into(),
        currency: "KRW".into(),
        canceled: false,
        unpaid: false,
        buyer: Person {
            ext_id: "customer".into(),
            name: "홍길동".into(),
            tel: "+821000000000".into(),
            email: "buyer@example.com".into(),
        },
        to: Person {
            name: "Jane Doe".into(),
            tel: "+821011111111".into(),
            ..Default::default()
        },
        zip: "06100".into(),
        address: "서울 강남구 테헤란로 1 101호".into(),
        memo: "문 앞에 두세요".into(),
        lines: vec![OrderLine {
            ext_id: "l1".into(),
            product_ext: PRODUCT.into(),
            variant_ext: "v1".into(),
            sku: "P000117-01".into(),
            name: "캠핑 랜턴".into(),
            option: "검정".into(),
            qty: 3,
            amount: 27000.0,
            canceled: false,
            sent: None,
        }],
    };
    assert_eq!(orders, [expected]);
}

#[test]
fn writes_addresses_the_way_of_the_country() {
    let a = json!({
        "address1": "1 Main St", "address2": "Apt 2", "city": "Austin", "province": "Texas",
        "country": "United States", "countryCodeV2": "US",
    });
    assert_eq!(
        address(&a),
        "1 Main St, Apt 2, Austin, Texas, United States"
    );
    let a = json!({ "address1": "서울 강남구 테헤란로 1", "city": "강남구", "province": "서울", "countryCodeV2": "KR" });
    assert_eq!(address(&a), "서울 강남구 테헤란로 1");
    assert_eq!(address(&Value::Null), "");
}

#[test]
fn reads_cancelled_refunded_and_sent_lines() {
    let log = Log::default();
    let http = mock(&log, |_, _| {
        let mut sent = order(
            "o1",
            "2026-12-20T01:00:00Z",
            json!([
                item("all", 2, 2, 0),
                item("half", 3, 3, 1),
                item("refunded", 2, 0, 0),
                item("one back", 3, 2, 2)
            ]),
        );
        let parcel = |status: &str, number: &str, lines: &[&str]| {
            let lines: Vec<Value> = lines
                .iter()
                .map(|l| json!({ "quantity": 2, "lineItem": { "id": l } }))
                .collect();
            json!({
                "id": number, "status": status, "trackingInfo": [{ "company": "CJ대한통운", "number": number }],
                "fulfillmentLineItems": { "nodes": lines },
            })
        };
        sent["node"]["fulfillments"] = json!([
            parcel("CANCELLED", "111", &["all"]),
            parcel("SUCCESS", "222", &["all", "half", "refunded"])
        ]);
        let mut canceled = order("o2", "2026-12-20T02:00:00Z", json!([item("l1", 1, 1, 1)]));
        canceled["node"]["cancelledAt"] = json!("2026-12-20T02:00:00Z");
        page(false, vec![sent, canceled])
    });
    let (orders, ..) = shop(&http).orders(&from("2026-12-01T00:00:00Z")).unwrap();
    let parcel = Some(("CJ대한통운".to_string(), "222".to_string()));
    let lines: Vec<_> = orders[0]
        .lines
        .iter()
        .map(|l| (l.qty, l.amount, l.canceled, l.sent.clone()))
        .collect();
    assert_eq!(
        lines,
        [
            (2, 27000.0, false, parcel.clone()),
            (3, 27000.0, false, None),
            (2, 27000.0, true, parcel),
            (2, 18000.0, false, None),
        ]
    );
    assert!(!orders[0].canceled);
    assert!(orders[1].canceled && orders[1].lines[0].canceled);
    assert_eq!(names(&log), ["Orders"]);
}

#[test]
fn reads_long_orders_to_the_end() {
    let log = Log::default();
    let rows = |ids: &[&str]| -> Vec<Value> {
        ids.iter()
            .map(|l| json!({ "quantity": 1, "lineItem": { "id": l } }))
            .collect()
    };
    let http = mock(&log, move |name, vars| match name {
        "Orders" => {
            let mut o = order("o1", "2026-12-20T01:00:00Z", json!([item("l1", 1, 1, 0)]));
            o["node"]["lineItems"]["pageInfo"] = json!({ "hasNextPage": true, "endCursor": "c1" });
            o["node"]["fulfillments"] = json!([{ "id": "f1", "status": "SUCCESS", "trackingInfo": [], "fulfillmentLineItems": { "nodes": rows(&["l1"]) } }]);
            page(false, vec![o])
        }
        "Lines" => {
            let (id, more) = if vars["after"] == "c1" {
                ("l2", true)
            } else {
                ("l3", false)
            };
            let lines = json!({ "pageInfo": { "hasNextPage": more, "endCursor": "c2" }, "nodes": [item(id, 1, 1, 0)] });
            data(json!({ "order": { "lineItems": lines } }))
        }
        "Shipments" => data(json!({ "order": { "fulfillments": [{
            "id": "f1", "status": "SUCCESS", "trackingInfo": [{ "company": "한진택배", "number": "5" }],
            "fulfillmentLineItems": { "pageInfo": { "hasNextPage": true, "endCursor": "s1" }, "nodes": rows(&["l1", "l2"]) },
        }] } })),
        "Shipped" => {
            assert_eq!(vars, &json!({ "id": "f1", "after": "s1" }));
            let page = json!({ "pageInfo": { "hasNextPage": false }, "nodes": rows(&["l3"]) });
            data(json!({ "node": { "fulfillmentLineItems": page } }))
        }
        other => panic!("unexpected {other}"),
    });
    let (orders, ..) = shop(&http).orders(&from("2026-12-01T00:00:00Z")).unwrap();
    let lines: Vec<(&str, &str)> = orders[0]
        .lines
        .iter()
        .map(|l| (l.ext_id.as_str(), l.sent.as_ref().unwrap().1.as_str()))
        .collect();
    assert_eq!(lines, [("l1", "5"), ("l2", "5"), ("l3", "5")]);
}

#[test]
fn reads_orders_without_the_right_to_personal_data() {
    let log = Log::default();
    let http = mock(&log, |_, _| {
        let mut o = order("o1", "2026-12-20T01:00:00Z", json!([item("l1", 1, 1, 1)]));
        for hidden in ["customer", "email", "shippingAddress"] {
            o["node"][hidden] = Value::Null;
        }
        let mut answer = page(false, vec![o]);
        answer["errors"] = json!([
            { "message": "This app is not approved to access the Customer object.", "path": ["orders", "edges", 0, "node", "customer"] },
            { "message": "Access denied for customer field.", "extensions": { "code": "ACCESS_DENIED" } },
        ]);
        answer
    });
    let (orders, ..) = shop(&http).orders(&from("2026-12-01T00:00:00Z")).unwrap();
    assert_eq!((orders.len(), orders[0].lines.len()), (1, 1));
    assert_eq!(
        (&orders[0].buyer, &orders[0].to, orders[0].address.as_str()),
        (&Person::default(), &Person::default(), "")
    );
}

#[test]
fn stops_when_orders_cannot_be_read() {
    let refused = |error: Value| {
        let log = Log::default();
        let http = mock(&log, move |_, _| json!({ "data": null, "errors": [error] }));
        shop(&http).orders(&Value::Null).unwrap_err()
    };
    let no_scope = json!({ "message": "Access denied for orders field.", "extensions": { "code": "ACCESS_DENIED" } });
    assert_eq!(refused(no_scope), Fail::Auth);
    let words = "This app is not approved to access the Order object.";
    assert_eq!(
        refused(json!({ "message": words })),
        Fail::Said(words.into())
    );

    // A field lost to another error is not an empty field.
    let log = Log::default();
    let http = mock(&log, |_, _| {
        let mut answer = page(false, vec![order("o1", "2026-12-20T01:00:00Z", json!([]))]);
        answer["errors"] = json!([{ "message": "Internal error.", "extensions": { "code": "INTERNAL_SERVER_ERROR" } }]);
        answer
    });
    assert_eq!(shop(&http).orders(&Value::Null), Err(Fail::Http(500)));
}

#[test]
fn does_not_take_hidden_stock_for_no_stock() {
    let log = Log::default();
    let http = mock(&log, |name, _| match name {
        "Stock" | "Read" => {
            let mut v = variant("v1", "P000117", "1");
            v["inventoryItem"] = Value::Null;
            json!({
                "data": { "nodes": [v], "product": product("ACTIVE", json!([v])) },
                "errors": [{ "message": "Access denied for inventoryItem field.", "extensions": { "code": "ACCESS_DENIED" } }],
            })
        }
        other => usual(other),
    });
    assert_eq!(
        shop(&http).set_variants_on(PRODUCT, &[("v1".into(), false)]),
        Err(Fail::Auth)
    );
    assert_eq!(shop(&http).read(PRODUCT), Err(Fail::Auth));
}

#[test]
fn asks_for_smaller_pages_when_one_costs_too_much() {
    let log = Log::default();
    let http = mock(&log, |_, vars| {
        if vars["first"].as_i64() > Some(10) {
            return json!({ "errors": [{ "message": "Query cost is 2003", "extensions": { "code": "MAX_COST_EXCEEDED" } }] });
        }
        page(false, vec![order("o1", "2026-12-20T01:00:00Z", json!([]))])
    });
    assert_eq!(shop(&http).orders(&Value::Null).unwrap().0.len(), 1);
    let sizes: Vec<Value> = asked(&log, "Orders")
        .iter()
        .map(|v| v["first"].clone())
        .collect();
    assert_eq!(sizes, [50, 20, 10]);
}

fn throttled() -> Value {
    json!({
        "errors": [{ "message": "Throttled", "extensions": { "code": "THROTTLED" } }],
        "extensions": { "cost": {
            "requestedQueryCost": 700,
            "throttleStatus": { "maximumAvailable": 2000.0, "currentlyAvailable": 150, "restoreRate": 100.0 },
        } },
    })
}

#[test]
fn keeps_finished_orders_when_asked_to_wait() {
    let log = Log::default();
    let long = |id: &str| {
        let mut o = order(id, "2026-12-20T01:00:00Z", json!([]));
        o["node"]["lineItems"]["pageInfo"] = json!({ "hasNextPage": true, "endCursor": "c1" });
        o
    };
    let http = mock(&log, move |name, vars| {
        match (name, vars["after"].as_str()) {
            ("Orders", None) => page(
                false,
                vec![order("o1", "2026-12-20T01:00:00Z", json!([])), long("o2")],
            ),
            ("Orders", Some("after o1")) => page(false, vec![long("o2")]),
            ("Lines", _) => throttled(),
            other => panic!("{other:?}"),
        }
    });
    let (orders, cursor, more) = shop(&http).orders(&from("2026-12-01T00:00:00Z")).unwrap();
    assert_eq!(
        (orders.len(), orders[0].ext_id.as_str(), more),
        (1, "o1", true)
    );
    assert_eq!(
        (&cursor["since"], &cursor["after"]),
        (&json!("2026-12-01T00:00:00Z"), &json!("after o1"))
    );
    assert_eq!(shop(&http).orders(&cursor), Err(Fail::Rate(6)));
}

#[test]
fn says_how_long_to_wait() {
    let log = Log::default();
    let http = mock(&log, |_, _| throttled());
    assert_eq!(shop(&http).about().err(), Some(Fail::Rate(6)));
    let http = Mock::new(|_: &Req| Resp {
        status: 429,
        headers: HashMap::from([("retry-after".into(), "2.0".into())]),
        body: vec![],
    });
    assert_eq!(shop(&http).about().err(), Some(Fail::Rate(2)));
    let http = mock(&log, |_, _| json!({ "errors": "Unavailable Shop" }));
    assert_eq!(
        shop(&http).about().err(),
        Some(Fail::Said("Unavailable Shop".into()))
    );
}

fn todo(id: &str, status: &str, place: Option<&str>, lines: &[(&str, i64)]) -> Value {
    let lines: Vec<Value> = lines
        .iter()
        .map(|(l, n)| json!({ "id": format!("{id}-{l}"), "remainingQuantity": n, "lineItem": { "id": l } }))
        .collect();
    json!({
        "id": id, "status": status, "assignedLocation": { "location": place.map(|p| json!({ "id": p })) },
        "lineItems": { "pageInfo": { "hasNextPage": false }, "nodes": lines },
    })
}

fn parcels_of(parcels: &[(&str, &str, i64)]) -> Value {
    let parcels: Vec<Value> = parcels
        .iter()
        .map(|(number, line, n)| {
            json!({
                "id": number, "status": "SUCCESS", "trackingInfo": [{ "company": "CJ대한통운", "number": number }],
                "fulfillmentLineItems": {
                    "pageInfo": { "hasNextPage": false }, "nodes": [{ "quantity": n, "lineItem": { "id": line } }],
                },
            })
        })
        .collect();
    data(json!({ "order": { "fulfillments": parcels } }))
}

fn open(todos: &[Value]) -> Value {
    data(
        json!({ "order": { "fulfillmentOrders": { "pageInfo": { "hasNextPage": false }, "nodes": todos } } }),
    )
}

#[test]
fn sends_lines_once() {
    let log = Log::default();
    let sent = Mutex::new(false);
    let http = mock(&log, |name, _| {
        let done = *sent.lock().unwrap();
        match name {
            "Shipments" if done => parcels_of(&[("6890-1234-5678", "l1", 2)]),
            "Shipments" => parcels_of(&[]),
            "Open" => open(&[todo("fo1", "OPEN", Some("seoul"), &[("l1", 3), ("l2", 1)])]),
            other => {
                *sent.lock().unwrap() = true;
                usual(other)
            }
        }
    });
    let lines = [("l1".to_string(), 2)];
    shop(&http)
        .send("o1", &lines, "CJ대한통운", "689012345678")
        .unwrap();
    // One of the line is still open, so only the number tells that this parcel is there already.
    shop(&http)
        .send("o1", &lines, "CJ대한통운", "689012345678")
        .unwrap();
    assert_eq!(
        asked(&log, "Fulfill"),
        [json!({ "fulfillment": {
            "notifyCustomer": true,
            "trackingInfo": {
                "company": "CJ대한통운",
                "number": "689012345678",
                "url": "https://trace.cjlogistics.com/next/tracking.html?wblNo=689012345678",
            },
            "lineItemsByFulfillmentOrder": [
                { "fulfillmentOrderId": "fo1", "fulfillmentOrderLineItems": [{ "id": "fo1-l1", "quantity": 2 }] },
            ],
        } })]
    );
    assert_eq!(names(&log), ["Shipments", "Open", "Fulfill", "Shipments"]);
}

#[test]
fn sends_from_each_place_apart_and_held_ones_last() {
    let log = Log::default();
    let http = mock(&log, |name, vars| match name {
        "Shipments" => parcels_of(&[]),
        "Open" => {
            let mut long = todo("fo2", "OPEN", Some("busan"), &[("l1", 1)]);
            long["lineItems"]["pageInfo"] = json!({ "hasNextPage": true, "endCursor": "c1" });
            open(&[
                todo("held", "ON_HOLD", Some("seoul"), &[("l4", 1)]),
                todo("closed", "CLOSED", Some("seoul"), &[("l1", 5)]),
                todo("fo1", "OPEN", Some("seoul"), &[("l1", 1)]),
                long,
                todo("fo3", "IN_PROGRESS", Some("seoul"), &[("l3", 1)]),
            ])
        }
        "OpenLines" => {
            assert_eq!(vars, &json!({ "id": "fo2", "after": "c1" }));
            data(json!({ "fulfillmentOrder": todo("fo2", "OPEN", None, &[("l2", 1)]) }))
        }
        "Fulfill" if vars.to_string().contains("held") => data(
            json!({ "fulfillmentCreate": { "userErrors": [{ "message": "Fulfillment order held has an unfulfillable status= on_hold." }] } }),
        ),
        other => usual(other),
    });
    let lines = [
        ("l1".to_string(), 2),
        ("l2".to_string(), 1),
        ("l3".to_string(), 1),
        ("l4".to_string(), 1),
    ];
    let sent = shop(&http).send("o1", &lines, "", "");
    assert!(matches!(sent, Err(Fail::Said(m)) if m.contains("on_hold")));
    let calls: Vec<Vec<String>> = asked(&log, "Fulfill")
        .iter()
        .map(|v| {
            assert!(v["fulfillment"].get("trackingInfo").is_none());
            list(&v["fulfillment"]["lineItemsByFulfillmentOrder"])
                .iter()
                .map(|f| text(&f["fulfillmentOrderId"]))
                .collect()
        })
        .collect();
    assert_eq!(calls, [vec!["fo1", "fo3"], vec!["fo2"], vec!["held"]]);
    assert_eq!(
        asked(&log, "Fulfill")[1]["fulfillment"]["lineItemsByFulfillmentOrder"][0]["fulfillmentOrderLineItems"],
        json!([{ "id": "fo2-l1", "quantity": 1 }, { "id": "fo2-l2", "quantity": 1 }])
    );
}

#[test]
fn leaves_lines_sent_in_the_shop_alone() {
    let log = Log::default();
    let http = mock(&log, |name, _| match name {
        "Shipments" => parcels_of(&[("999", "l1", 1)]),
        "Open" => open(&[todo("fo1", "CLOSED", None, &[("l1", 0)])]),
        other => panic!("unexpected {other}"),
    });
    assert_eq!(
        shop(&http).send("o1", &[("l1".into(), 1)], "로젠택배", "123"),
        Ok(())
    );
    // Neither sent nor waiting: cancelled or refunded in the shop.
    assert_eq!(
        shop(&http).send("o1", &[("l2".into(), 1)], "로젠택배", "123"),
        Err(Fail::Gone)
    );
    let http = mock(&log, |_, _| data(json!({ "order": null })));
    assert_eq!(
        shop(&http).send("none", &[("l1".into(), 1)], "로젠택배", "123"),
        Err(Fail::Gone)
    );
}

#[test]
fn links_korean_couriers() {
    for (name, start) in [
        ("한진택배", "https://www.hanjin.com/"),
        ("로젠택배", "https://www.ilogen.com/"),
        ("우체국택배", "https://service.epost.go.kr/"),
        ("롯데택배", "https://www.lotteglogis.com/"),
    ] {
        let info = tracking(name, "1234-5678").unwrap();
        assert_eq!(
            (&info["company"], &info["number"]),
            (&json!(name), &json!("1234-5678"))
        );
        let url = text(&info["url"]);
        assert!(url.starts_with(start) && url.ends_with("12345678"), "{url}");
    }
    assert_eq!(
        tracking("DHL Express", "1"),
        Some(json!({ "company": "DHL Express", "number": "1" }))
    );
    assert_eq!(
        tracking("한진택배", ""),
        Some(json!({ "company": "한진택배" }))
    );
}
