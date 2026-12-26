mod gql;
#[cfg(test)]
mod tests;

use crate::link::{Order, OrderLine, Person};
use crate::net::{Body, Fail, Http, Req, json as body};
use crate::util;
use chrono::Duration;
use serde_json::{Value, json};
use std::collections::HashMap;

pub const VERSION: &str = "2026-10";

/// What the store owner turns on for the app.
pub const SCOPES: [&str; 6] = [
    "write_products",
    "write_publications",
    "write_inventory",
    "read_orders",
    "read_customers",
    "write_merchant_managed_fulfillment_orders",
];

/// Not the app's own namespace: the code must survive the owner making the app again.
const NAMESPACE: &str = "tting_shop";
const KEY: &str = "code";

/// Longest list an input takes.
const MOST: usize = 250;

/// Orders in a page and rows inside each. A page over the cost limit is asked again smaller.
const SIZES: [(i64, i64); 4] = [(50, 10), (20, 10), (10, 5), (3, 3)];

/// The order search can lag behind a change, so a finished read starts again a little earlier.
const OVERLAP_MINUTES: i64 = 10;

/// A store and the key made from its owner's app.
pub struct Shop<'a> {
    pub http: &'a dyn Http,
    /// `our-store.myshopify.com`
    pub store: String,
    pub token: String,
}

pub struct Token {
    pub access: String,
    /// Seconds it lasts.
    pub lasts: u64,
}

pub struct About {
    pub name: String,
    pub currency: String,
    /// The granted scopes that are missing for this plugin.
    pub missing: Vec<String>,
}

pub enum Media {
    Url(String),
    File {
        name: String,
        mime: String,
        bytes: Vec<u8>,
    },
}

pub struct Draft {
    /// Ours. Kept on the product so a second try finds the first one.
    pub code: String,
    pub title: String,
    pub html: String,
    pub category: String,
    pub vendor: String,
    /// Name of the option when there is more than one variant.
    pub option_name: String,
    pub variants: Vec<DraftVariant>,
    pub media: Vec<Media>,
}

pub struct DraftVariant {
    pub sku: String,
    pub option: String,
    pub price: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Made {
    pub product: String,
    /// Address of the product in the store admin.
    pub admin_url: String,
    pub active: bool,
    pub variants: Vec<MadeVariant>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MadeVariant {
    pub ext_id: String,
    pub sku: String,
    pub price: f64,
    /// Buyers can order it now.
    pub on: bool,
}

struct Shipment {
    company: String,
    numbers: Vec<String>,
    /// Line key and quantity.
    lines: Vec<(String, i64)>,
}

/// `our-store.myshopify.com` from any way of writing it. Nothing else may receive the secret.
pub fn domain(store: &str) -> Result<String, Fail> {
    let typed = store.trim().to_lowercase();
    let bare = typed
        .split_once("://")
        .map_or(typed.as_str(), |(_, rest)| rest);
    let bare = bare
        .strip_prefix("admin.shopify.com/store/")
        .unwrap_or(bare);
    let host = bare.split(['/', '?', '#']).next().unwrap_or_default();
    let name = host.strip_suffix(".myshopify.com").unwrap_or(host);
    let valid = !name.is_empty()
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if valid {
        Ok(format!("{name}.myshopify.com"))
    } else {
        Err(Fail::Said(format!(
            "Not a myshopify.com address: {}",
            store.trim()
        )))
    }
}

/// Client credentials grant.
pub fn token(http: &dyn Http, store: &str, id: &str, secret: &str) -> Result<Token, Fail> {
    let form = [
        ("grant_type", "client_credentials"),
        ("client_id", id.trim()),
        ("client_secret", secret.trim()),
    ];
    let form = form.map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
    let url = format!("https://{}/admin/oauth/access_token", domain(store)?);
    let r = http.send(Req::post(url, Body::Form(form)).header("Accept", "application/json"))?;
    if r.status == 400 {
        return Err(Fail::Auth);
    }
    let v = body(r)?;
    let access = text(&v["access_token"]);
    match v["expires_in"].as_u64() {
        Some(lasts) if !access.is_empty() => Ok(Token { access, lasts }),
        _ => Err(Fail::Bad),
    }
}

impl Shop<'_> {
    pub fn about(&self) -> Result<About, Fail> {
        let data = self.call(gql::ABOUT, json!({}))?;
        let granted: Vec<String> = list(&data["currentAppInstallation"]["accessScopes"])
            .iter()
            .map(|s| text(&s["handle"]))
            .collect();
        let has = |need: &str| {
            granted.iter().any(|g| {
                g == need
                    || need
                        .strip_prefix("read_")
                        .is_some_and(|n| g.strip_prefix("write_") == Some(n))
            })
        };
        Ok(About {
            name: text(&data["shop"]["name"]),
            currency: text(&data["shop"]["currencyCode"]),
            missing: SCOPES
                .iter()
                .filter(|s| !has(s))
                .map(|s| s.to_string())
                .collect(),
        })
    }

    /// The product made from our `code` before, if any.
    pub fn find(&self, code: &str) -> Result<Option<Made>, Fail> {
        let (data, errors) = self.ask(gql::FIND, json!({ "by": custom_id(code) }))?;
        // A store where nothing was made yet has no definition for the code and answers with this error.
        if !errors.is_empty() && errors.iter().all(|e| kind(e) == "NOT_FOUND") {
            return Ok(None);
        }
        self.maybe(&settle(data, &errors)?["product"])
    }

    pub fn read(&self, product: &str) -> Result<Option<Made>, Fail> {
        self.maybe(&self.call(gql::READ, json!({ "id": product }))?["product"])
    }

    /// Makes the product and puts it on sale in the online store.
    pub fn create(&self, draft: &Draft) -> Result<Made, Fail> {
        let mut made = match self.find(&draft.code)? {
            Some(made) => made,
            None => self.make(draft)?,
        };
        if !made.active {
            self.set_active(&made.product, true)?;
            made.active = true;
        }
        // Again for a product found: the first try may have stopped before this step.
        self.publish(&made.product)?;
        Ok(made)
    }

    /// `prices`: variant key and price.
    pub fn set_prices(&self, product: &str, prices: &[(String, f64)]) -> Result<(), Fail> {
        for part in prices.chunks(MOST) {
            let variants: Vec<Value> = part
                .iter()
                .map(|(id, price)| json!({ "id": id, "price": decimal(*price) }))
                .collect();
            self.change(product, variants)?;
        }
        Ok(())
    }

    /// `false` stops selling: the product leaves the online store.
    pub fn set_active(&self, product: &str, on: bool) -> Result<(), Fail> {
        let status = if on { "ACTIVE" } else { "DRAFT" };
        self.run(
            gql::STATUS,
            json!({ "product": { "id": product, "status": status } }),
        )?;
        Ok(())
    }

    /// Shows single variants as sold out (`false`) or sells them again.
    pub fn set_variants_on(&self, product: &str, on: &[(String, bool)]) -> Result<(), Fail> {
        for part in on.chunks(MOST) {
            let variants = part
                .iter()
                .map(|(id, on)| {
                    let mut v = selling(*on);
                    v["id"] = json!(id);
                    v
                })
                .collect();
            self.change(product, variants)?;
        }
        let off: Vec<&String> = on.iter().filter(|(_, on)| !on).map(|(id, _)| id).collect();
        self.empty(&off)
    }

    /// Orders changed since the cursor (`Null`: made in the last 30 days), one page.
    pub fn orders(&self, cursor: &Value) -> Result<(Vec<Order>, Value, bool), Fail> {
        let from = |key: &str| cursor[key].as_str().map(String::from);
        let made = from("made").unwrap_or_else(|| util::ago(Duration::days(30)));
        let mut since = from("since").unwrap_or_else(|| made.clone());
        let page = self.order_page(&since, &cursor["after"])?;
        let mut more = page["pageInfo"]["hasNextPage"] == true;
        let mut found = vec![];
        let mut last = None;
        for edge in list(&page["edges"]) {
            let node = &edge["node"];
            if when(&node["createdAt"])? >= made {
                match self.order(node) {
                    Ok(order) => found.push(order),
                    // Keeps what is done, or a page of large orders could hit the rate limit every time.
                    Err(_) if last.is_some() => {
                        more = true;
                        break;
                    }
                    Err(e) => return Err(e),
                }
            }
            last = Some(edge);
        }
        let mut after = Value::Null;
        match last {
            // Not `updatedAt`: it can be newer than the place in the search, and orders between would be lost.
            Some(edge) if more => after = edge["cursor"].clone(),
            Some(edge) => {
                let at = util::read_time(&text(&edge["node"]["updatedAt"])).ok_or(Fail::Bad)?;
                since = util::stamp(at - Duration::minutes(OVERLAP_MINUTES));
            }
            None => more = false,
        }
        Ok((
            found,
            json!({ "made": made, "since": since, "after": after }),
            more,
        ))
    }

    /// Tells the store that these lines of an order were sent. Sending the same lines again changes nothing.
    pub fn send(
        &self,
        order: &str,
        lines: &[(String, i64)],
        courier: &str,
        number: &str,
    ) -> Result<(), Fail> {
        let shipped = self.shipments(order)?;
        let parcel = plain(number);
        let mut left: Vec<(&str, i64)> = lines
            .iter()
            .map(|(line, qty)| {
                let done: i64 = shipped
                    .iter()
                    .filter(|s| !parcel.is_empty() && s.numbers.iter().any(|n| plain(n) == parcel))
                    .flat_map(|s| &s.lines)
                    .filter(|(l, _)| l == line)
                    .map(|(_, n)| n)
                    .sum();
                (line.as_str(), qty - done)
            })
            .filter(|(_, qty)| *qty > 0)
            .collect();
        if left.is_empty() {
            return Ok(());
        }
        let batches = self.batches(order, &mut left)?;
        if batches.is_empty() {
            let sent = lines.iter().any(|(line, _)| {
                shipped
                    .iter()
                    .any(|s| s.lines.iter().any(|(l, _)| l == line))
            });
            return if sent { Ok(()) } else { Err(Fail::Gone) };
        }
        for batch in batches {
            let mut fulfillment =
                json!({ "notifyCustomer": true, "lineItemsByFulfillmentOrder": batch });
            if let Some(info) = tracking(courier, number) {
                fulfillment["trackingInfo"] = info;
            }
            self.run(gql::FULFILL, json!({ "fulfillment": fulfillment }))?;
        }
        Ok(())
    }

    fn ask(&self, query: &str, vars: Value) -> Result<(Value, Vec<Value>), Fail> {
        let url = format!(
            "https://{}/admin/api/{VERSION}/graphql.json",
            domain(&self.store)?
        );
        let req = Req::post(
            url,
            Body::Json(json!({ "query": query, "variables": vars })),
        )
        .header("X-Shopify-Access-Token", self.token.as_str());
        let mut v = body(self.http.send(req)?)?;
        let errors = match v["errors"].take() {
            Value::Null => vec![],
            Value::Array(errors) => errors,
            other => {
                return Err(Fail::Said(
                    other
                        .as_str()
                        .map_or_else(|| other.to_string(), String::from),
                ));
            }
        };
        if errors.iter().any(|e| kind(e) == "THROTTLED") {
            return Err(Fail::Rate(wait(&v["extensions"]["cost"])));
        }
        Ok((v["data"].take(), errors))
    }

    fn call(&self, query: &str, vars: Value) -> Result<Value, Fail> {
        let (data, errors) = self.ask(query, vars)?;
        settle(data, &errors)
    }

    /// A mutation with one root field.
    fn run(&self, query: &str, vars: Value) -> Result<Value, Fail> {
        let data = self.call(query, vars)?;
        let payload = data
            .as_object()
            .and_then(|d| d.values().next())
            .ok_or(Fail::Bad)?;
        match list(&payload["userErrors"]) {
            [] => Ok(payload.clone()),
            errors => Err(said(errors)),
        }
    }

    /// Every row of a connection. `first` is the page already there, `Null` when there is none.
    fn all(&self, query: &str, id: &Value, path: &str, first: &Value) -> Result<Vec<Value>, Fail> {
        let mut rows = list(&first["nodes"]).to_vec();
        let mut after = if first.is_null() {
            Some(Value::Null)
        } else {
            next(first)
        };
        while let Some(place) = after {
            let data = self.call(query, json!({ "id": id, "after": place }))?;
            let page = data.pointer(path).ok_or(Fail::Gone)?;
            rows.extend_from_slice(list(&page["nodes"]));
            after = next(page).filter(|n| *n != place);
        }
        Ok(rows)
    }

    fn maybe(&self, p: &Value) -> Result<Option<Made>, Fail> {
        if p.is_null() {
            Ok(None)
        } else {
            self.made(p).map(Some)
        }
    }

    fn made(&self, p: &Value) -> Result<Made, Fail> {
        let product = text(&p["id"]);
        let number = product.rsplit('/').next().unwrap_or_default();
        let variants = self.all(gql::VARIANTS, &p["id"], "/product/variants", &p["variants"])?;
        Ok(Made {
            admin_url: format!("https://{}/admin/products/{number}", domain(&self.store)?),
            active: matches!(p["status"].as_str(), Some("ACTIVE" | "UNLISTED")),
            variants: variants
                .iter()
                .map(|v| MadeVariant {
                    ext_id: text(&v["id"]),
                    sku: text(&v["sku"]),
                    price: amount(&v["price"]),
                    on: v["inventoryItem"]["tracked"] != true
                        || v["inventoryPolicy"] == "CONTINUE"
                        || whole(&v["inventoryQuantity"]) > 0,
                })
                .collect(),
            product,
        })
    }

    fn make(&self, d: &Draft) -> Result<Made, Fail> {
        self.define()?;
        let single = d.variants.len() == 1;
        // The names Shopify itself gives to a product without options.
        let option = match d.option_name.trim() {
            _ if single => "Title",
            "" => "Option",
            name => name,
        };
        let value = |v: &DraftVariant| {
            if single {
                "Default Title".into()
            } else {
                v.option.trim().to_string()
            }
        };
        let variants: Vec<Value> = d
            .variants
            .iter()
            .map(|v| {
                let mut made = selling(true);
                made["sku"] = json!(v.sku);
                made["price"] = json!(decimal(v.price));
                made["optionValues"] = json!([{ "optionName": option, "name": value(v) }]);
                made
            })
            .collect();
        let values: Vec<Value> = d
            .variants
            .iter()
            .map(|v| json!({ "name": value(v) }))
            .collect();
        let mut metafield = custom_id(&d.code)["customId"].take();
        metafield["type"] = json!("id");
        let mut input = json!({
            "title": d.title,
            "descriptionHtml": d.html,
            "productType": d.category,
            "status": "ACTIVE",
            "metafields": [metafield],
            "files": self.files(d)?,
            "productOptions": [{ "name": option, "position": 1, "values": values }],
            "variants": variants,
        });
        if !d.vendor.trim().is_empty() {
            input["vendor"] = json!(d.vendor);
        }
        let payload = self.run(
            gql::MAKE,
            json!({ "by": custom_id(&d.code), "input": input }),
        )?;
        self.maybe(&payload["product"])?.ok_or(Fail::Bad)
    }

    /// Looking a product up by our code needs a definition of type `id`, which also keeps the code unique.
    fn define(&self) -> Result<(), Fail> {
        let definition = json!({
            "name": "tting shop code",
            "namespace": NAMESPACE,
            "key": KEY,
            "type": "id",
            "ownerType": "PRODUCT",
        });
        let data = self.call(gql::DEFINE, json!({ "definition": definition }))?;
        let errors = list(&data["metafieldDefinitionCreate"]["userErrors"]);
        if errors.iter().all(|e| e["code"] == "TAKEN") {
            Ok(())
        } else {
            Err(said(errors))
        }
    }

    fn files(&self, d: &Draft) -> Result<Vec<Value>, Fail> {
        let input: Vec<Value> = d
            .media
            .iter()
            .filter_map(|m| match m {
                Media::File { name, mime, .. } => {
                    Some(json!({ "resource": "IMAGE", "filename": name, "mimeType": mime, "httpMethod": "PUT" }))
                }
                Media::Url(_) => None,
            })
            .collect();
        let uploads = if input.is_empty() {
            Value::Null
        } else {
            self.run(gql::UPLOADS, json!({ "input": input }))?
        };
        let mut targets = list(&uploads["stagedTargets"]).iter();
        d.media
            .iter()
            .map(|m| {
                let source = match m {
                    Media::Url(url) => url.clone(),
                    Media::File { mime, bytes, .. } => {
                        self.upload(targets.next().ok_or(Fail::Bad)?, mime, bytes)?
                    }
                };
                Ok(json!({ "originalSource": source, "contentType": "IMAGE", "alt": d.title }))
            })
            .collect()
    }

    /// The answer is the address the product takes the image from.
    fn upload(&self, target: &Value, mime: &str, bytes: &[u8]) -> Result<String, Fail> {
        let mut req = Req::get(text(&target["url"]));
        req.method = "PUT";
        req.body = Some(Body::Bytes(mime.to_string(), bytes.to_vec()));
        for p in list(&target["parameters"]) {
            req = req.header(&text(&p["name"]), text(&p["value"]));
        }
        match self.http.send(req)?.status {
            200..=299 => Ok(text(&target["resourceUrl"])),
            n => Err(Fail::Http(n)),
        }
    }

    fn publish(&self, product: &str) -> Result<(), Fail> {
        let data = self.call(gql::PUBLICATIONS, json!({}))?;
        let channels = list(&data["publications"]["nodes"]);
        // The title may be translated; planned publishing is what only online stores have.
        let store = channels
            .iter()
            .find(|c| c["catalog"]["title"] == "Online Store")
            .or_else(|| {
                channels
                    .iter()
                    .find(|c| c["supportsFuturePublishing"] == true)
            })
            .ok_or_else(|| Fail::Said("This store has no Online Store sales channel.".into()))?;
        self.run(
            gql::PUBLISH,
            json!({ "id": product, "input": [{ "publicationId": store["id"] }] }),
        )?;
        Ok(())
    }

    fn change(&self, product: &str, variants: Vec<Value>) -> Result<(), Fail> {
        self.run(gql::CHANGE, json!({ "id": product, "variants": variants }))?;
        Ok(())
    }

    /// Takes the stock left at every location to zero: a tracked variant still sells while one has some.
    fn empty(&self, variants: &[&String]) -> Result<(), Fail> {
        let mut quantities = vec![];
        for ids in variants.chunks(10) {
            let data = self.call(gql::STOCK, json!({ "ids": ids }))?;
            for item in list(&data["nodes"])
                .iter()
                .map(|v| &v["inventoryItem"])
                .filter(|i| !i.is_null())
            {
                let path = "/inventoryItem/inventoryLevels";
                for level in self.all(gql::LEVELS, &item["id"], path, &item["inventoryLevels"])? {
                    if whole(&level["quantities"][0]["quantity"]) > 0 {
                        quantities.push(json!({
                            "inventoryItemId": item["id"],
                            "locationId": level["location"]["id"],
                            "quantity": 0,
                            "changeFromQuantity": null,
                        }));
                    }
                }
            }
        }
        for part in quantities.chunks(MOST) {
            let input = json!({ "name": "available", "reason": "correction", "quantities": part });
            self.run(gql::EMPTY, json!({ "input": input, "key": util::new_id() }))?;
        }
        Ok(())
    }

    fn order_page(&self, since: &str, after: &Value) -> Result<Value, Fail> {
        let heavy = |e: &Value| matches!(kind(e), "MAX_COST_EXCEEDED" | "INTERNAL_SERVER_ERROR");
        let mut answer = Err(Fail::Bad);
        for (first, inner) in SIZES {
            let query = format!("updated_at:>='{since}'");
            answer = self.ask(
                gql::ORDERS,
                json!({ "first": first, "inner": inner, "after": after, "query": query }),
            );
            match &answer {
                Ok((_, errors)) if errors.iter().any(heavy) => {}
                Err(Fail::Http(500..=599)) => {}
                _ => break,
            }
        }
        let (mut data, errors) = answer?;
        // Without the right to personal data only those fields are missing, and the orders still count.
        if data["orders"].is_object() && errors.iter().all(denied) {
            return Ok(data["orders"].take());
        }
        Ok(settle(data, &errors)?["orders"].take())
    }

    fn order(&self, o: &Value) -> Result<Order, Fail> {
        let canceled = !o["cancelledAt"].is_null();
        let lines = self.all(gql::LINES, &o["id"], "/order/lineItems", &o["lineItems"])?;
        let brief = list(&o["fulfillments"]);
        let mut sent = parcels(
            brief
                .iter()
                .filter_map(|f| shipment(f, list(&f["fulfillmentLineItems"]["nodes"]))),
        );
        let done = |l: &Value| whole(&l["unfulfilledQuantity"]) == 0;
        if !brief.is_empty()
            && lines
                .iter()
                .any(|l| done(l) && !sent.contains_key(&text(&l["id"])))
        {
            sent = parcels(self.shipments(&text(&o["id"]))?.into_iter());
        }
        let (customer, billing, to) = (&o["customer"], &o["billingAddress"], &o["shippingAddress"]);
        Ok(Order {
            ext_id: text(&o["id"]),
            no: text(&o["name"]),
            at: when(&o["createdAt"])?,
            currency: text(&o["currencyCode"]),
            canceled,
            unpaid: matches!(
                o["displayFinancialStatus"].as_str(),
                Some("PENDING" | "PARTIALLY_PAID" | "EXPIRED" | "VOIDED")
            ),
            buyer: Person {
                ext_id: text(&customer["id"]),
                name: either([name(customer), name(billing)]),
                tel: either([
                    text(&o["phone"]),
                    text(&customer["defaultPhoneNumber"]["phoneNumber"]),
                    text(&billing["phone"]),
                ]),
                email: either([
                    text(&o["email"]),
                    text(&customer["defaultEmailAddress"]["emailAddress"]),
                ]),
            },
            to: Person {
                name: name(to),
                tel: text(&to["phone"]),
                ..Default::default()
            },
            zip: text(&to["zip"]),
            address: address(to),
            memo: text(&o["note"]),
            lines: lines
                .iter()
                .map(|l| {
                    let sent = sent.get(&text(&l["id"])).filter(|_| done(l)).cloned();
                    line(l, canceled, sent)
                })
                .collect(),
        })
    }

    fn shipments(&self, order: &str) -> Result<Vec<Shipment>, Fail> {
        let data = self.call(gql::SHIPMENTS, json!({ "id": order }))?;
        if data["order"].is_null() {
            return Err(Fail::Gone);
        }
        let mut found = vec![];
        for f in list(&data["order"]["fulfillments"]) {
            let path = "/node/fulfillmentLineItems";
            found.extend(shipment(
                f,
                &self.all(gql::SHIPPED, &f["id"], path, &f["fulfillmentLineItems"])?,
            ));
        }
        Ok(found)
    }

    /// What is still to be sent of `left`, one entry for each call: a call takes one location only.
    fn batches(&self, order: &str, left: &mut [(&str, i64)]) -> Result<Vec<Vec<Value>>, Fail> {
        let mut open = self.all(
            gql::OPEN,
            &json!(order),
            "/order/fulfillmentOrders",
            &Value::Null,
        )?;
        open.retain(|f| {
            !matches!(
                f["status"].as_str(),
                Some("CLOSED" | "CANCELLED" | "INCOMPLETE")
            )
        });
        // Held or planned ones go last and alone, so Shopify's refusal of them does not stop the others.
        let ready = |f: &Value| matches!(f["status"].as_str(), Some("OPEN" | "IN_PROGRESS"));
        open.sort_by_key(|f| !ready(f));
        let mut batches: Vec<((bool, String), Vec<Value>)> = vec![];
        for f in &open {
            let mut items = vec![];
            for item in self.all(
                gql::OPEN_LINES,
                &f["id"],
                "/fulfillmentOrder/lineItems",
                &f["lineItems"],
            )? {
                let line = item["lineItem"]["id"].as_str().unwrap_or_default();
                let Some((_, want)) = left.iter_mut().find(|(l, want)| *l == line && *want > 0)
                else {
                    continue;
                };
                let take = whole(&item["remainingQuantity"]).min(*want);
                if take > 0 {
                    *want -= take;
                    items.push(json!({ "id": item["id"], "quantity": take }));
                }
            }
            if items.is_empty() {
                continue;
            }
            let place = either([
                text(&f["assignedLocation"]["location"]["id"]),
                text(&f["id"]),
            ]);
            let part = json!({ "fulfillmentOrderId": f["id"], "fulfillmentOrderLineItems": items });
            let key = (ready(f), place);
            match batches.iter_mut().find(|(k, _)| *k == key) {
                Some((_, parts)) => parts.push(part),
                None => batches.push((key, vec![part])),
            }
        }
        Ok(batches.into_iter().map(|(_, parts)| parts).collect())
    }
}

fn custom_id(code: &str) -> Value {
    json!({ "customId": { "namespace": NAMESPACE, "key": KEY, "value": code } })
}

/// Untracked variants always sell; tracked ones without stock show as sold out.
fn selling(on: bool) -> Value {
    json!({ "inventoryPolicy": "DENY", "inventoryItem": { "tracked": !on } })
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().trim().to_string()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn whole(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

fn amount(v: &Value) -> f64 {
    v.as_str().and_then(|s| s.parse().ok()).unwrap_or(0.0)
}

fn cents(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn decimal(v: f64) -> String {
    cents(v).to_string()
}

fn plain(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).collect()
}

fn when(v: &Value) -> Result<String, Fail> {
    util::read_time(&text(v)).map(util::stamp).ok_or(Fail::Bad)
}

fn either<const N: usize>(from: [String; N]) -> String {
    from.into_iter().find(|s| !s.is_empty()).unwrap_or_default()
}

fn next(page: &Value) -> Option<Value> {
    (page["pageInfo"]["hasNextPage"] == true).then(|| page["pageInfo"]["endCursor"].clone())
}

fn kind(error: &Value) -> &str {
    error["extensions"]["code"].as_str().unwrap_or_default()
}

/// A missing scope, or protected customer data the app is not approved for.
fn denied(error: &Value) -> bool {
    kind(error) == "ACCESS_DENIED"
        || error["message"]
            .as_str()
            .is_some_and(|m| m.contains("not approved"))
}

fn settle(data: Value, errors: &[Value]) -> Result<Value, Fail> {
    let any = |code: &str| errors.iter().any(|e| kind(e) == code);
    match errors {
        [] if data.is_object() => Ok(data),
        [] => Err(Fail::Bad),
        _ if any("ACCESS_DENIED") => Err(Fail::Auth),
        _ if any("INTERNAL_SERVER_ERROR") => Err(Fail::Http(500)),
        _ => Err(said(errors)),
    }
}

fn said(errors: &[Value]) -> Fail {
    let mut words: Vec<String> = errors.iter().map(|e| text(&e["message"])).collect();
    words.dedup();
    Fail::Said(words.join(" / "))
}

/// Seconds until the points for the query are back.
fn wait(cost: &Value) -> u64 {
    let status = &cost["throttleStatus"];
    let points = |v: &Value| v.as_f64().unwrap_or(0.0);
    let short = points(&cost["requestedQueryCost"]) - points(&status["currentlyAvailable"]);
    let speed = points(&status["restoreRate"]).max(1.0);
    ((short / speed).ceil().max(1.0) as u64).min(60)
}

fn shipment(f: &Value, items: &[Value]) -> Option<Shipment> {
    if matches!(
        f["status"].as_str(),
        Some("CANCELLED" | "ERROR" | "FAILURE")
    ) {
        return None;
    }
    let info = list(&f["trackingInfo"]);
    Some(Shipment {
        company: info
            .first()
            .map(|i| text(&i["company"]))
            .unwrap_or_default(),
        numbers: info.iter().map(|i| text(&i["number"])).collect(),
        lines: items
            .iter()
            .map(|i| (text(&i["lineItem"]["id"]), whole(&i["quantity"])))
            .collect(),
    })
}

/// Courier and number by line.
fn parcels(shipments: impl Iterator<Item = Shipment>) -> HashMap<String, (String, String)> {
    shipments
        .flat_map(|s| {
            let parcel = (s.company, s.numbers.join(", "));
            s.lines
                .into_iter()
                .map(move |(line, _)| (line, parcel.clone()))
        })
        .collect()
}

fn line(l: &Value, canceled: bool, sent: Option<(String, String)>) -> OrderLine {
    let paid = |v: &Value| amount(&v["shopMoney"]["amount"]);
    // `discountedTotalSet` leaves out discounts on the whole order; the allocations have them all.
    let cut: f64 = list(&l["discountAllocations"])
        .iter()
        .map(|d| paid(&d["allocatedAmountSet"]))
        .sum();
    let total = paid(&l["originalTotalSet"]) - cut;
    let (bought, now) = (whole(&l["quantity"]), whole(&l["currentQuantity"]));
    let partly = now > 0 && now < bought;
    let option = text(&l["variantTitle"]);
    OrderLine {
        ext_id: text(&l["id"]),
        product_ext: text(&l["product"]["id"]),
        variant_ext: text(&l["variant"]["id"]),
        sku: text(&l["sku"]),
        name: text(&l["title"]),
        option: if option == "Default Title" {
            String::new()
        } else {
            option
        },
        qty: if partly { now } else { bought },
        amount: cents(if partly {
            total * now as f64 / bought as f64
        } else {
            total
        }),
        canceled: canceled || now == 0,
        sent,
    }
}

fn east_asian(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}'))
}

/// Shopify writes the given name first, which is the wrong way round for 홍길동.
fn name(p: &Value) -> String {
    let (given, family) = (text(&p["firstName"]), text(&p["lastName"]));
    if east_asian(&family) {
        return format!("{family}{given}");
    }
    either([
        text(&p["name"]),
        format!("{given} {family}").trim().to_string(),
    ])
}

fn address(a: &Value) -> String {
    let street = text(&a["address1"]);
    let [province, city, rest, company, country] =
        ["province", "city", "address2", "company", "country"].map(|k| text(&a[k]));
    if matches!(a["countryCodeV2"].as_str(), Some("KR" | "JP" | "CN" | "TW")) {
        // Buyers often type the whole address in the street line.
        let area = [province, city]
            .into_iter()
            .filter(|p| !street.contains(p.as_str()));
        let parts: Vec<String> = area
            .chain([street.clone(), rest, company])
            .filter(|p| !p.is_empty())
            .collect();
        return parts.join(" ");
    }
    let parts: Vec<String> = [company, street, rest, city, province, country]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect();
    parts.join(", ")
}

fn tracking(courier: &str, number: &str) -> Option<Value> {
    let (company, number) = (courier.trim(), number.trim());
    let mut info = json!({});
    if !company.is_empty() {
        info["company"] = json!(company);
    }
    if !number.is_empty() {
        info["number"] = json!(number);
        if let Some(url) = tracking_url(company, &plain(number)) {
            info["url"] = json!(url);
        }
    }
    (info != json!({})).then_some(info)
}

/// Shopify makes the address itself for couriers it knows, and knows none of the Korean ones.
fn tracking_url(company: &str, number: &str) -> Option<String> {
    let page = [
        (
            "대한통운",
            "https://trace.cjlogistics.com/next/tracking.html?wblNo=",
        ),
        (
            "한진",
            "https://www.hanjin.com/kor/CMS/DeliveryMgr/WaybillResult.do?mCode=MN038&schLang=KR&wblnumText2=",
        ),
        ("로젠", "https://www.ilogen.com/web/personal/trace/"),
        (
            "우체국",
            "https://service.epost.go.kr/trace.RetrieveDomRigiTraceList.comm?sid1=",
        ),
        (
            "롯데",
            "https://www.lotteglogis.com/home/reservation/tracking/linkView?InvNo=",
        ),
    ];
    page.iter()
        .find(|(name, _)| company.contains(name))
        .map(|(_, url)| format!("{url}{number}"))
}
